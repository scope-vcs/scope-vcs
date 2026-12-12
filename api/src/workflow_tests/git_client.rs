use super::native_vcs::Native;
use super::*;
use std::process::Output;

pub(super) struct TempGitRepo(pub(super) PathBuf);

impl Deref for TempGitRepo {
    type Target = FsPath;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AsRef<FsPath> for TempGitRepo {
    fn as_ref(&self) -> &FsPath {
        &self.0
    }
}

impl Drop for TempGitRepo {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

pub(super) fn temp_git_repo(label: &str) -> TempGitRepo {
    let repo = unique_test_path(label);
    if let Err(error) = std::fs::remove_dir_all(&repo)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        panic!("{error}");
    }
    fs::create_dir_all(&repo).unwrap();
    run_git(
        None,
        &["init", "-b", "main", repo.to_str().unwrap()],
        "init test repo",
    )
    .unwrap();
    TempGitRepo(repo)
}

pub(super) fn unique_test_path(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "scope-vcs-{label}-{}-{}",
        std::process::id(),
        unix_now()
    ))
}

pub(super) fn commit_all(repo: &FsPath, message: &str) {
    run_git(
        Some(repo),
        &[
            "-c",
            "user.name=Scope Test",
            "-c",
            "user.email=scope-test@example.test",
            "commit",
            "-m",
            message,
        ],
        "commit test repo",
    )
    .unwrap();
}

pub(super) fn clone_with_bearer(
    remote: &str,
    destination: &FsPath,
    bearer_header_value: &str,
    action: &str,
) {
    let header = format!("http.{remote}.extraHeader=Authorization: {bearer_header_value}");
    run_git(
        None,
        &[
            "-c",
            &header,
            "clone",
            remote,
            destination.to_str().unwrap(),
        ],
        action,
    )
    .unwrap();
}

pub(super) fn git_head_oid(repo: &FsPath) -> String {
    git_stdout_text(repo, &["rev-parse", "HEAD"], "read git head")
        .unwrap()
        .trim()
        .to_string()
}

pub(super) fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

pub(super) struct ViewRepo {
    pub(super) native: Native,
    origin: String,
    _server: TestServer,
    root: tempfile::TempDir,
}

impl TestClient for ViewRepo {
    fn app(&self) -> axum::Router {
        self.native.app.clone()
    }
}

impl ViewRepo {
    pub(super) async fn serve(native: Native) -> Self {
        let (origin, server) = spawn_test_server(&native.state).await;
        Self {
            native,
            origin,
            _server: server,
            root: tempfile::tempdir().unwrap(),
        }
    }

    pub(super) fn state(&self) -> &AppState {
        &self.native.state
    }

    pub(super) fn url(&self, git_view: &str) -> String {
        format!("{}/git/{git_view}/{TEST_REPO_ID}", self.origin)
    }

    pub(super) fn dir(&self, name: &str) -> std::path::PathBuf {
        self.root.path().join(name)
    }

    pub(super) async fn git(&self, dir: &str, bearer: Option<&str>, args: &[&str]) -> Output {
        let mut command = std::process::Command::new("git");
        command
            .current_dir(self.root.path())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", "user.name=View Tester"])
            .args(["-c", "user.email=view-tester@example.com"])
            .args(["-c", "commit.gpgsign=false", "-c", "credential.helper="]);
        if let Some(bearer) = bearer {
            command
                .arg("-c")
                .arg(format!("http.extraHeader=Authorization: {bearer}"));
        }
        if !dir.is_empty() {
            command.arg("-C").arg(self.dir(dir));
        }
        command.args(args);
        tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap()
    }

    pub(super) async fn ok(&self, dir: &str, bearer: Option<&str>, args: &[&str]) -> String {
        let output = self.git(dir, bearer, args).await;
        assert!(output.status.success(), "git {args:?}: {}", text(&output));
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    pub(super) async fn clone(&self, git_view: &str, bearer: Option<&str>, dir: &str) -> Output {
        let url = self.url(git_view);
        self.git("", bearer, &["clone", "--quiet", &url, dir]).await
    }

    pub(super) async fn clone_ok(&self, git_view: &str, bearer: Option<&str>, dir: &str) {
        let cloned = self.clone(git_view, bearer, dir).await;
        assert!(cloned.status.success(), "{}", text(&cloned));
    }

    pub(super) async fn commit(&self, dir: &str, files: &[(&str, &str)], message: &str) -> String {
        for (path, contents) in files {
            let path = self.dir(dir).join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        self.ok(dir, None, &["add", "-A"]).await;
        self.ok(dir, None, &["commit", "--quiet", "-m", message])
            .await;
        self.ok(dir, None, &["rev-parse", "HEAD"]).await
    }

    pub(super) async fn push(
        &self,
        dir: &str,
        bearer: &str,
        git_view: &str,
        refspec: &str,
    ) -> Output {
        let url = self.url(git_view);
        self.git(dir, Some(bearer), &["push", &url, refspec]).await
    }

    pub(super) async fn push_ok(&self, dir: &str, bearer: &str, git_view: &str, refspec: &str) {
        let pushed = self.push(dir, bearer, git_view, refspec).await;
        assert!(pushed.status.success(), "{}", text(&pushed));
    }

    pub(super) async fn pull(&self, dir: &str, bearer: &str) {
        self.ok(dir, Some(bearer), &["pull", "--quiet", "--ff-only"])
            .await;
    }

    pub(super) async fn files(&self, dir: &str) -> Vec<String> {
        self.ok(dir, None, &["ls-files"])
            .await
            .lines()
            .map(str::to_string)
            .collect()
    }

    pub(super) fn read(&self, dir: &str, path: &str) -> Option<String> {
        fs::read_to_string(self.dir(dir).join(path)).ok()
    }

    pub(super) async fn has_object(&self, dir: &str, oid: &str) -> bool {
        self.git(dir, None, &["cat-file", "-e", oid])
            .await
            .status
            .success()
    }

    pub(super) async fn remote_main(&self, git_view: &str, bearer: &str) -> String {
        let url = self.url(git_view);
        let listed = self
            .ok("", Some(bearer), &["ls-remote", &url, "refs/heads/main"])
            .await;
        listed.split_whitespace().next().unwrap().to_string()
    }

    pub(super) async fn native_main(&self, main_view: &str) -> String {
        let zones = find_repo(self.state(), TEST_REPO_OWNER, TEST_REPO_NAME)
            .await
            .unwrap()
            .repo_config
            .views()
            .view_zones(&view(main_view))
            .into_iter()
            .collect::<Vec<_>>();
        self.state()
            .metadata
            .native_vcs()
            .main_oid(TEST_REPO_ID, &zones)
            .await
            .unwrap()
            .unwrap()
    }

    pub(super) async fn frontier(&self) -> BTreeMap<ZoneId, u64> {
        self.native
            .sync("private", &bearer_header(), false)
            .await
            .frontier
    }

    pub(super) async fn change(&self, request_id: &str) -> serde_json::Value {
        let uri = format!("/v1/repos/{TEST_REPO_ID}/requests/{request_id}");
        self.get(uri, &bearer_header()).ok().await["request"]["change"].clone()
    }

    pub(super) async fn fetch_requests(&self, dir: &str, bearer: Option<&str>, git_view: &str) {
        let url = self.url(git_view);
        let refspec = "+refs/requests/*:refs/remotes/scope/*";
        self.ok(dir, bearer, &["fetch", "--quiet", &url, refspec])
            .await;
    }

    pub(super) async fn push_err(
        &self,
        (dir, bearer, git_view): (&str, &str, &str),
        refspec: &str,
        reason: &str,
    ) {
        let pushed = self.push(dir, bearer, git_view, refspec).await;
        let output = text(&pushed);
        assert!(!pushed.status.success(), "{output}");
        assert!(output.contains(reason), "{output}");
    }
}
