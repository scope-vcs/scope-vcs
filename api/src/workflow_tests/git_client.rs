use super::*;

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
        crate::git::storage::discard_dir(&self.0);
    }
}

pub(super) fn temp_git_repo(label: &str) -> TempGitRepo {
    let repo = unique_test_path(label);
    crate::git::storage::remove_dir_if_exists(&repo).unwrap();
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

pub(super) fn configure_bearer_header(repo: &FsPath, remote: &str, bearer: &str) {
    run_git(
        Some(repo),
        &[
            "config",
            "--replace-all",
            &format!("http.{remote}.extraHeader"),
            &format!("Authorization: {bearer}"),
            "^Authorization: ",
        ],
        "configure bearer header",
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
