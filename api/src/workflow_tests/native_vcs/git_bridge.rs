use super::*;
use std::{path::PathBuf, process::Output};

mod anchors;
mod cutover;
mod stacks;

struct GitBridge {
    native: Native,
    origin: String,
    _server: TestServer,
    root: tempfile::TempDir,
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

impl GitBridge {
    async fn start(native: Native) -> Self {
        let (origin, server) = spawn_test_server(&native.state).await;
        Self {
            native,
            origin,
            _server: server,
            root: tempfile::tempdir().unwrap(),
        }
    }

    fn url(&self, view: &str) -> String {
        format!(
            "{}/git/{view}/{TEST_REPO_OWNER}/{TEST_REPO_NAME}",
            self.origin
        )
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    async fn git(&self, dir: &str, bearer: Option<&str>, args: &[&str]) -> Output {
        let mut command = std::process::Command::new("git");
        command
            .current_dir(self.root.path())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args([
                "-c",
                "user.name=Git Tester",
                "-c",
                "user.email=tester@example.com",
            ])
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

    async fn ok(&self, dir: &str, bearer: Option<&str>, args: &[&str]) -> String {
        let output = self.git(dir, bearer, args).await;
        assert!(output.status.success(), "git {args:?}: {}", text(&output));
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    async fn clone(&self, view: &str, bearer: Option<&str>, dir: &str) -> Output {
        let url = self.url(view);
        self.git("", bearer, &["clone", "--quiet", &url, dir]).await
    }

    async fn commit(&self, dir: &str, files: &[(&str, &str)], message: &str) {
        for (path, contents) in files {
            let path = self.dir(dir).join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        self.ok(dir, None, &["add", "-A"]).await;
        self.ok(dir, None, &["commit", "--quiet", "-m", message])
            .await;
    }

    async fn clone_ok(&self, view: &str, bearer: Option<&str>, dir: &str) {
        let cloned = self.clone(view, bearer, dir).await;
        assert!(cloned.status.success(), "{}", text(&cloned));
    }

    async fn push(&self, dir: &str, bearer: &str, view: &str, refspec: &str) -> Output {
        let url = self.url(view);
        self.git(dir, Some(bearer), &["push", &url, refspec]).await
    }

    async fn push_ok(&self, dir: &str, bearer: &str, view: &str, refspec: &str) {
        let pushed = self.push(dir, bearer, view, refspec).await;
        assert!(pushed.status.success(), "{}", text(&pushed));
    }

    async fn push_err(&self, (dir, bearer, view): (&str, &str, &str), refspec: &str, reason: &str) {
        let pushed = self.push(dir, bearer, view, refspec).await;
        let output = text(&pushed);
        assert!(!pushed.status.success(), "{output}");
        assert!(output.contains(reason), "{output}");
    }

    fn read(&self, dir: &str, path: &str) -> Option<String> {
        fs::read_to_string(self.dir(dir).join(path)).ok()
    }

    async fn frontier(&self) -> BTreeMap<ZoneId, u64> {
        self.native.sync("private", &owner(), false).await.frontier
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn git_first_push_initializes_native_repo_and_clones_respect_views() {
    let bridge =
        GitBridge::start(native_with(true, RepoLifecycleState::AwaitingFirstPush).await).await;
    let anonymous = bridge.clone("public", None, "early").await;
    assert!(!anonymous.status.success(), "{}", text(&anonymous));

    bridge
        .ok("", None, &["init", "--quiet", "-b", "main", "seed"])
        .await;
    let files = [
        ("README.md", "hello from git\n"),
        ("src/lib.rs", "pub fn lib() {}\n"),
        ("secret/key.txt", "private key material\n"),
    ];
    bridge.commit("seed", &files, "Initial import").await;
    bridge
        .push_ok("seed", &owner(), "private", "HEAD:refs/heads/main")
        .await;

    let opened = bridge.native.open("private", &owner()).await;
    assert_eq!(
        manifest_paths(&opened, "public"),
        ["/README.md", "/src/lib.rs"]
    );
    assert_eq!(manifest_paths(&opened, "private"), ["/secret/key.txt"]);

    bridge.clone_ok("private", Some(&owner()), "private").await;
    assert_eq!(
        bridge.read("private", "secret/key.txt").as_deref(),
        Some(files[2].1)
    );
    let log = bridge
        .ok("private", None, &["log", "--format=%an|%s"])
        .await;
    assert_eq!(log, "owner|Initial import");

    bridge.clone_ok("public", None, "public").await;
    assert_eq!(
        bridge.read("public", "README.md").as_deref(),
        Some(files[0].1)
    );
    assert_eq!(bridge.read("public", "secret/key.txt"), None);
    let objects = bridge
        .ok("public", None, &["rev-list", "--objects", "--all"])
        .await;
    assert!(!objects.contains("secret"), "{objects}");
    let blobs = bridge
        .ok(
            "public",
            None,
            &["cat-file", "--batch-all-objects", "--batch-check"],
        )
        .await;
    assert_eq!(blobs.matches(" blob ").count(), 2, "{blobs}");

    let deletes = [
        DeltaOp::Delete {
            path: ScopePath::parse("/README.md").unwrap(),
        },
        DeltaOp::Delete {
            path: ScopePath::parse("/src/lib.rs").unwrap(),
        },
    ];
    bridge
        .native
        .push("private", &owner(), &deletes, Vec::new())
        .await;
    let hidden = bridge.clone("public", None, "hidden").await;
    assert!(!hidden.status.success(), "{}", text(&hidden));
    assert!(bridge.read("hidden", "secret/key.txt").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn git_push_and_pull_fast_forward_across_native_writes() {
    let bridge = GitBridge::start(native().await).await;
    let readme = b"version one\n".to_vec();
    bridge
        .native
        .push(
            "private",
            &owner(),
            &[upsert("/README.md", &readme)],
            vec![upload(&readme)],
        )
        .await;
    bridge.clone_ok("private", Some(&owner()), "a").await;
    let first = bridge.ok("a", None, &["rev-parse", "HEAD"]).await;
    let remote = bridge.url("private");
    let listed = bridge
        .ok(
            "",
            Some(&owner()),
            &["ls-remote", &remote, "refs/heads/main"],
        )
        .await;
    assert!(listed.starts_with(&first), "{listed}");

    let guide = b"native guide\n".to_vec();
    bridge
        .native
        .push(
            "private",
            &owner(),
            &[upsert("/docs/guide.md", &guide)],
            vec![upload(&guide)],
        )
        .await;
    bridge
        .ok("a", Some(&owner()), &["pull", "--quiet", "--ff-only"])
        .await;
    assert_eq!(
        bridge.read("a", "docs/guide.md").as_deref(),
        Some("native guide\n")
    );
    let parent = bridge.ok("a", None, &["rev-parse", "HEAD~1"]).await;
    assert_eq!(parent, first);

    bridge
        .commit(
            "a",
            &[("README.md", "version two\n")],
            "Edit readme over Git",
        )
        .await;
    bridge
        .push_ok("a", &owner(), "private", "HEAD:refs/heads/main")
        .await;
    let synced = bridge.native.sync("private", &owner(), true).await;
    assert!(
        synced
            .objects
            .iter()
            .any(|object| object.bytes == b"version two\n")
    );
    let history = bridge
        .native
        .json_ok(
            "GET",
            &routes::repo_history(TEST_REPO_OWNER, TEST_REPO_NAME),
            &owner(),
            None,
        )
        .await;
    assert!(
        history.to_string().contains("Edit readme over Git"),
        "{history}"
    );

    bridge.clone_ok("private", Some(&owner()), "b").await;
    assert_eq!(
        bridge.read("b", "README.md").as_deref(),
        Some("version two\n")
    );
    bridge
        .ok("a", Some(&owner()), &["pull", "--quiet", "--rebase"])
        .await;
    let a_head = bridge.ok("a", None, &["rev-parse", "HEAD"]).await;
    assert_eq!(a_head, bridge.ok("b", None, &["rev-parse", "HEAD"]).await);

    bridge
        .commit("a", &[("notes.txt", "from a\n")], "Add notes")
        .await;
    bridge
        .push_ok("a", &owner(), "private", "HEAD:refs/heads/main")
        .await;
    bridge
        .ok("b", Some(&owner()), &["pull", "--quiet", "--ff-only"])
        .await;
    assert_eq!(bridge.read("b", "notes.txt").as_deref(), Some("from a\n"));

    bridge
        .ok("b", None, &["reset", "--quiet", "--hard", "HEAD~1"])
        .await;
    bridge
        .commit("b", &[("stale.txt", "behind\n")], "Stale")
        .await;
    let before = bridge.frontier().await;
    bridge
        .push_err(
            ("b", &owner(), "private"),
            "+HEAD:refs/heads/main",
            "fast-forward",
        )
        .await;
    assert_eq!(bridge.frontier().await, before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restricted_git_pushes_cannot_touch_private_or_control_paths() {
    let bridge = GitBridge::start(native().await).await;
    let member = member();
    bridge.native.seed_main().await;
    bridge.clone_ok("public", Some(&member), "member").await;
    assert_eq!(bridge.read("member", "secret/key.txt"), None);
    let before = bridge.frontier().await;
    for (path, reason) in [
        (
            "secret/leak.txt",
            "request view cannot change path /secret/leak.txt",
        ),
        (
            ".scope/config.toml",
            "maintainer-controlled path /.scope/config.toml",
        ),
    ] {
        bridge.commit("member", &[(path, "nope\n")], "Sneak").await;
        let member_push = ("member", member.as_str(), "public");
        bridge
            .push_err(member_push, "HEAD:refs/heads/main", reason)
            .await;
        assert_eq!(bridge.frontier().await, before);
        bridge
            .ok(
                "member",
                None,
                &["reset", "--quiet", "--hard", "origin/main"],
            )
            .await;
    }
    bridge
        .push_err(
            ("member", &member, "public"),
            "HEAD:refs/tags/v1",
            "refs/requests/<branch> only",
        )
        .await;

    bridge
        .commit("member", &[("README.md", "member edit\n")], "Member edit")
        .await;
    bridge
        .push_ok("member", &member, "public", "HEAD:refs/heads/main")
        .await;
    bridge.clone_ok("private", Some(&owner()), "owner").await;
    assert_eq!(
        bridge.read("owner", "README.md").as_deref(),
        Some("member edit\n")
    );
    assert_eq!(
        bridge
            .read("owner", "secret/key.txt")
            .as_deref()
            .map(str::as_bytes),
        Some(requests::KEY)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn git_pushes_to_request_refs_record_mergeable_native_revisions() {
    let bridge = GitBridge::start(native().await).await;
    bridge.native.seed_main().await;
    let request_id = bridge
        .native
        .start_request_id(&owner(), "git-feature", "private")
        .await;
    bridge.clone_ok("private", Some(&owner()), "work").await;
    bridge
        .ok("work", None, &["checkout", "--quiet", "-b", "feature"])
        .await;
    bridge
        .commit(
            "work",
            &[("feature.txt", "feature over git\n")],
            "Add feature",
        )
        .await;
    bridge
        .push_ok(
            "work",
            &owner(),
            "private",
            "HEAD:refs/requests/git-feature",
        )
        .await;

    let changes = bridge.native.changes(&owner(), &request_id, "").await;
    assert_eq!(requests::changed_paths(&changes), ["feature.txt"]);
    assert_eq!(
        changes["revisions"].as_array().unwrap().len(),
        1,
        "{changes}"
    );
    let revision_id = changes["comparison"]["revision_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, diff) = bridge
        .native
        .file_diff(&owner(), &request_id, &revision_id, "feature.txt")
        .await;
    assert_eq!(status, StatusCode::OK, "{diff}");
    assert_eq!(diff["new_content"]["text"], "feature over git\n", "{diff}");

    let remote = bridge.url("private");
    let listed = bridge
        .ok(
            "",
            Some(&owner()),
            &["ls-remote", &remote, "refs/requests/*"],
        )
        .await;
    assert!(listed.ends_with("refs/requests/git-feature"), "{listed}");
    bridge
        .ok(
            "work",
            Some(&owner()),
            &["fetch", "--quiet", &remote, "refs/requests/git-feature"],
        )
        .await;
    let fetched = bridge
        .ok("work", None, &["show", "FETCH_HEAD:feature.txt"])
        .await;
    assert_eq!(fetched, "feature over git");

    bridge
        .push_err(
            ("work", &owner(), "private"),
            "HEAD:refs/requests/nope",
            "no open request named nope",
        )
        .await;

    let (status, merged) = bridge.native.submit_and_merge(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    bridge
        .ok("work", None, &["checkout", "--quiet", "main"])
        .await;
    bridge
        .ok("work", Some(&owner()), &["pull", "--quiet", "--ff-only"])
        .await;
    assert_eq!(
        bridge.read("work", "feature.txt").as_deref(),
        Some("feature over git\n")
    );
}

fn git_uri(view: &str, service: &str) -> String {
    format!("/git/{view}/{TEST_REPO_OWNER}/{TEST_REPO_NAME}/{service}")
}

async fn receive_status(native: &Native, view: &str, bearer: Option<&str>) -> [StatusCode; 2] {
    let advertise = Request::builder()
        .method("GET")
        .uri(git_uri(view, "info/refs?service=git-receive-pack"));
    let upload = Request::builder()
        .method("POST")
        .uri(git_uri(view, "git-receive-pack"))
        .header(CONTENT_TYPE, "application/x-git-receive-pack-request");
    [
        native.send(advertise, bearer, Vec::new()).await.0,
        native.send(upload, bearer, b"0000".to_vec()).await.0,
    ]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_receive_pack_checks_access_before_state_or_work() {
    let stranger = bearer_header_for("user_native_stranger", "native-stranger@example.com");
    let disabled = native_with(false, RepoLifecycleState::Ready).await;
    for (view, bearer, expected) in [
        ("private", None, StatusCode::UNAUTHORIZED),
        ("private", Some(stranger.as_str()), StatusCode::NOT_FOUND),
        ("public", None, StatusCode::UNAUTHORIZED),
        (
            "private",
            Some("Bearer not-a-token"),
            StatusCode::UNAUTHORIZED,
        ),
    ] {
        let statuses = receive_status(&disabled, view, bearer).await;
        assert_eq!(statuses, [expected; 2], "{view} {bearer:?}");
    }
    assert_eq!(
        receive_status(&disabled, "private", Some(&owner())).await,
        [StatusCode::SERVICE_UNAVAILABLE; 2]
    );

    let enabled = native().await;
    enabled.seed_main().await;
    let before = enabled.sync("private", &owner(), false).await.frontier;
    assert_eq!(
        receive_status(&enabled, "public", Some(&stranger)).await,
        [StatusCode::FORBIDDEN; 2]
    );
    assert_eq!(
        receive_status(&enabled, "public", Some(&member())).await,
        [StatusCode::OK; 2]
    );
    let upload = Request::builder()
        .method("POST")
        .uri(git_uri("private", "git-receive-pack"))
        .header(CONTENT_TYPE, "application/x-git-receive-pack-request");
    let (status, body) = enabled.send(upload, Some(&owner()), b"0000".to_vec()).await;
    assert_eq!((status, body.len()), (StatusCode::OK, 0));
    assert_eq!(
        enabled.sync("private", &owner(), false).await.frontier,
        before
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn broken_request_refs_never_block_clone_fetch_or_push() {
    let bridge = GitBridge::start(native().await).await;
    let native = &bridge.native;
    native.seed_main().await;
    let bearer = owner();
    let request = |name: &'static str| async move {
        let id = native.start_request_id(&owner(), name, "private").await;
        let file = format!("/{name}.txt");
        let bytes = format!("{name}\n").into_bytes();
        native
            .revise_files(("private", &owner()), &id, &[(&file, &bytes)])
            .await;
        (id, bytes)
    };
    request("stale").await;
    for bytes in [b"later one\n".as_slice(), b"later two\n"] {
        native
            .push(
                "public",
                &member(),
                &[upsert("/later.txt", bytes)],
                vec![upload(bytes)],
            )
            .await;
    }
    native.prune_public().await;
    request("good").await;
    request("feat").await;
    let (nested, _) = request("nested").await;
    let (dotted, _) = request("dotted").await;
    let (purged, purged_bytes) = request("purged").await;
    let admin = native.state.metadata.admin();
    for sql in [
        "ALTER TABLE scope_requests DROP CONSTRAINT scope_request_identity_values".to_string(),
        format!("UPDATE scope_requests SET name = 'feat/sub' WHERE id = '{nested}'"),
        format!("UPDATE scope_requests SET name = 'dotted.' WHERE id = '{dotted}'"),
        format!(
            "DELETE FROM scope_vcs_objects WHERE object_id = '{}'",
            blob_id(&purged_bytes).to_hex()
        ),
    ] {
        admin.execute_for_tests(&sql).await.unwrap();
    }
    assert!(!purged.is_empty());

    bridge.clone_ok("private", Some(&bearer), "work").await;
    let remote = bridge.url("private");
    let listed = bridge
        .ok(
            "work",
            Some(&bearer),
            &["ls-remote", &remote, "refs/requests/*"],
        )
        .await;
    let refs = listed
        .lines()
        .filter_map(|line| line.split('\t').nth(1))
        .collect::<Vec<_>>();
    assert_eq!(refs, ["refs/requests/feat", "refs/requests/good"]);
    bridge
        .commit(
            "work",
            &[("after.txt", "after\n")],
            "Push past broken requests",
        )
        .await;
    bridge
        .push_ok("work", &bearer, "private", "HEAD:refs/heads/main")
        .await;
    bridge
        .ok(
            "work",
            Some(&bearer),
            &["fetch", "--quiet", &remote, "refs/requests/good"],
        )
        .await;
    assert_eq!(
        bridge
            .ok("work", None, &["show", "FETCH_HEAD:good.txt"])
            .await,
        "good"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn request_refs_only_accept_commits() {
    let bridge = GitBridge::start(native().await).await;
    bridge.native.seed_main().await;
    bridge
        .native
        .start_request_id(&owner(), "objects", "private")
        .await;
    bridge.clone_ok("private", Some(&owner()), "work").await;
    bridge
        .commit("work", &[("tagged.txt", "tagged\n")], "Tagged")
        .await;
    bridge
        .ok("work", None, &["tag", "-a", "v1", "-m", "annotated"])
        .await;
    let tree = bridge.ok("work", None, &["rev-parse", "HEAD^{tree}"]).await;
    let target = ("work", owner(), "private");
    for source in ["v1", tree.as_str()] {
        bridge
            .push_err(
                (target.0, &target.1, target.2),
                &format!("{source}:refs/requests/objects"),
                "only accepts commits",
            )
            .await;
    }
    bridge
        .push_ok("work", &owner(), "private", "HEAD:refs/requests/objects")
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn git_commit_ids_stay_stable_past_the_export_window() {
    let bridge = GitBridge::start(native().await).await;
    let native = &bridge.native;
    let commit = |index: usize| async move {
        let bytes = format!("revision {index}\n").into_bytes();
        native
            .push(
                "private",
                &owner(),
                &[upsert("/counter.txt", &bytes)],
                vec![upload(&bytes)],
            )
            .await;
    };
    for index in 0..300 {
        commit(index).await;
    }
    bridge.clone_ok("private", Some(&owner()), "work").await;
    let head = bridge.ok("work", None, &["rev-parse", "HEAD"]).await;
    let root = bridge
        .ok("work", None, &["rev-list", "--max-parents=0", "HEAD"])
        .await;
    let depth = bridge
        .ok("work", None, &["rev-list", "--count", "HEAD"])
        .await;
    assert!(depth.parse::<usize>().unwrap() <= 256, "{depth}");
    commit(300).await;
    bridge
        .ok("work", Some(&owner()), &["pull", "--quiet", "--ff-only"])
        .await;
    assert_eq!(
        bridge.ok("work", None, &["rev-parse", "HEAD~1"]).await,
        head
    );
    assert_eq!(
        bridge
            .ok("work", None, &["rev-list", "--max-parents=0", "HEAD"])
            .await,
        root
    );
    assert_eq!(
        bridge.read("work", "counter.txt").as_deref(),
        Some("revision 300\n")
    );
}
