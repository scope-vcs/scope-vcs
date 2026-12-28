mod requests;
mod server;
mod transport;
mod workspace_safety;

use crate::support::{TempDir, TestServer, repository_response, scope_json, session_response};
use axum::{Json, Router, routing::get};
use scope_vcs::blob_id;
use serde_json::{Value, json};
use server::{FakeRepo, REPO_ID, Shared};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const APP: &str = "export const app = 1;\n";

pub(crate) struct Harness {
    server: TestServer,
    pub(crate) repo: Shared,
    pub(crate) requests: requests::SharedRequests,
    pub(crate) home: TempDir,
    pub(crate) work: TempDir,
}

impl Harness {
    fn new() -> Self {
        Self::with_access("private")
    }

    pub(crate) fn with_access(view: &str) -> Self {
        let mut fake = FakeRepo::default();
        fake.commit(
            &[
                ("/README.md", Some("hello\n")),
                ("/AGENTS.md", Some("agent notes\n")),
                ("/src/app.ts", Some(APP)),
                ("/docs/old.md", Some("old\n")),
            ],
            false,
        );
        fake.commit(
            &[("/internal/secret.ts", Some("export const secret = 2;\n"))],
            true,
        );
        Self::serving(fake, view)
    }

    fn serving(fake: FakeRepo, view: &str) -> Self {
        let repo = Arc::new(Mutex::new(fake));
        let requests = requests::SharedRequests::default();
        let summary = {
            let (repo, view) = (repo.clone(), view.to_string());
            move || {
                let config = repo.lock().unwrap().config();
                let views_json = serde_json::to_value(config.views()).unwrap();
                let summary = repository_response(json!({
                    "id": REPO_ID,
                    "owner_handle": "owner",
                    "name": "repo",
                    "access": {"view": view, "can_push": true},
                    "zones": views_json["zones"],
                    "views": views_json["views"],
                }));
                (config, summary)
            }
        };
        let config_summary = summary.clone();
        let session_repo = repo.clone();
        let app = Router::new()
            .route(
                "/v1/cli/session",
                get(move || {
                    session_repo.lock().unwrap().session_calls += 1;
                    async { Json(session_response("usr_test", "owner", "o@example.test")) }
                }),
            )
            .route(
                "/v1/repos/owner/repo",
                get(move || {
                    let (_, summary) = summary();
                    async { Json(summary) }
                }),
            )
            .route(
                "/v1/repos/owner/repo/config",
                get(move || {
                    let (config, summary) = config_summary();
                    let response = json!({
                        "config": scope_api_contract::RepoConfig::from(config),
                        "config_hash": "hash",
                        "lifecycle_state": summary["lifecycle_state"].clone(),
                        "access": summary["access"].clone(),
                        "head_oid": null,
                    });
                    async { Json(response) }
                }),
            )
            .merge(server::router(repo.clone()))
            .merge(requests::router(requests.clone()));
        Self {
            server: TestServer::new(app),
            repo,
            requests,
            home: TempDir::new("native-home"),
            work: TempDir::new("native-work"),
        }
    }

    pub(crate) fn dir(&self, name: &str) -> PathBuf {
        self.work.path().join(name)
    }

    pub(crate) fn store(&self) -> PathBuf {
        let incarnation = self.repo.lock().unwrap().incarnation();
        scope_cli::native_vcs::store_root(
            self.home.path(),
            &self.server.api_url,
            REPO_ID,
            Some(&incarnation),
        )
        .unwrap()
    }

    pub(crate) fn output(&self, cwd: &Path, args: &[&str]) -> std::process::Output {
        self.output_in(self.home.path(), cwd, args)
    }

    pub(crate) fn output_in(&self, home: &Path, cwd: &Path, args: &[&str]) -> std::process::Output {
        self.command(home, cwd, args).output().unwrap()
    }

    fn command(&self, home: &Path, cwd: &Path, args: &[&str]) -> std::process::Command {
        let mut command = self.server.command(cwd);
        command.env("SCOPE_VCS_HOME", home).arg("--json").args(args);
        command
    }

    pub(crate) fn run(&self, cwd: &Path, args: &[&str]) -> Value {
        let mut command = self.command(self.home.path(), cwd, args);
        scope_json(&mut command)["result"].take()
    }

    pub(crate) fn failure(&self, cwd: &Path, args: &[&str]) -> String {
        let output = self.output(cwd, args);
        assert!(
            !output.status.success(),
            "scope {args:?} unexpectedly passed"
        );
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    pub(crate) fn clone_view(&self, name: &str, view: &str) -> Value {
        self.run(self.work.path(), &clone_args(name, view))
    }

    pub(crate) fn clone_private(&self) -> PathBuf {
        let result = self.clone_view("private", "private");
        assert_eq!(result["files"], 5, "{result}");
        self.dir("private")
    }

    pub(crate) fn commit(&self, files: &[(&str, Option<&str>)]) -> scope_vcs::ChangeId {
        self.repo.lock().unwrap().commit(files, false)
    }

    pub(crate) fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut self.repo.lock().unwrap().log)
    }
}

pub(crate) fn clone_args<'a>(name: &'a str, view: &'a str) -> [&'a str; 6] {
    ["clone", "owner/repo", name, "--view", view, "--native"]
}

pub(crate) fn read(path: PathBuf) -> String {
    fs::read_to_string(path).unwrap()
}

pub(crate) fn paths(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|path| path.as_str().unwrap().to_string())
        .collect()
}

#[test]
fn native_clone_and_public_workspace_share_one_store() {
    let harness = Harness::new();
    let result = harness.clone_view("private", "private");
    let private = harness.dir("private");
    assert_eq!(result["view"], "private");
    assert_eq!(result["repo_id"], REPO_ID);
    assert_eq!(result["slabs_fetched"], 0);
    assert_eq!(result["objects_stored"], 5);
    assert_eq!(result["files"], 5);
    assert_eq!(read(private.join("src/app.ts")), APP);
    assert_eq!(
        read(private.join("internal/secret.ts")),
        "export const secret = 2;\n"
    );
    assert!(private.join(".scope-workspace.json").is_file());
    let store = harness.store();
    let object = blob_id(APP.as_bytes()).to_hex();
    assert!(
        store
            .join("objects")
            .join(&object[..2])
            .join(&object)
            .is_file()
    );
    assert!(store.join("zones/public.json").is_file());
    assert!(store.join("workspaces.json").is_file());
    assert_eq!(harness.take_log(), ["open private", "objects private 5"]);

    fs::write(private.join("README.md"), "dirty private edit\n").unwrap();
    let added = harness.run(
        &private,
        &["workspace", "add", "../public", "--view", "public"],
    );
    let public = harness.dir("public");
    assert_eq!(added["view"], "public");
    assert_eq!(added["files"], 4);
    assert_eq!(added["round_trips"], 0);
    assert!(harness.take_log().is_empty());
    assert_eq!(read(public.join("README.md")), "hello\n");
    assert_eq!(read(public.join("src/app.ts")), APP);
    assert!(!public.join("internal").exists());
    assert_eq!(read(private.join("README.md")), "dirty private edit\n");

    let listed = harness.run(&public, &["workspace", "list"]);
    let listed = listed.as_array().unwrap();
    assert_eq!(listed.len(), 2);
    let views = listed
        .iter()
        .map(|entry| (entry["view"].clone(), entry["current"].clone()))
        .collect::<Vec<_>>();
    assert!(
        views.contains(&(json!("private"), json!(false))),
        "{views:?}"
    );
    assert!(views.contains(&(json!("public"), json!(true))), "{views:?}");
}

#[test]
fn workspace_status_reports_changes_protected_paths_and_leaks() {
    let harness = Harness::new();
    let private = harness.clone_private();
    let clean = harness.run(&private, &["workspace", "status"]);
    assert_eq!(clean["clean"], true);
    assert_eq!(clean["scanned_files"], 5);
    assert_eq!(clean["hashed_files"], 0);
    assert!(clean["dependency_analysis"].is_null());

    fs::write(private.join("README.md"), "changed\n").unwrap();
    fs::write(private.join("AGENTS.md"), "new agent rules\n").unwrap();
    fs::remove_file(private.join("docs/old.md")).unwrap();
    fs::write(
        private.join("src/leak.ts"),
        "import '../internal/secret';\n",
    )
    .unwrap();
    fs::create_dir_all(private.join(".scope")).unwrap();
    fs::write(private.join(".scope/notes.md"), "control\n").unwrap();

    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["clean"], false);
    assert_eq!(status["hashed_files"], 4, "{status}");
    let changes = status["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| {
            format!(
                "{} {} {} {}",
                change["status"].as_str().unwrap(),
                change["path"].as_str().unwrap(),
                change["zone"].as_str().unwrap(),
                change["protected"]
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        changes,
        [
            "added /.scope/notes.md private true",
            "modified /AGENTS.md public false",
            "modified /README.md public false",
            "deleted /docs/old.md public false",
            "added /src/leak.ts public false",
        ]
    );
    assert_eq!(paths(&status["protected_paths"]), ["/.scope/notes.md"]);
    assert_eq!(status["dependency_analysis"], "complete");
    assert_eq!(
        status["dependency_leaks"],
        json!([{
            "importer": "/src/leak.ts",
            "importer_zone": "public",
            "target": "/internal/secret.ts",
            "target_zone": "private",
            "leaked_views": ["public"],
        }])
    );

    let stderr = harness.failure(&private, &["workspace", "push", "-m", "blocked"]);
    assert!(stderr.contains("local policy blocks this push"), "{stderr}");
    assert!(stderr.contains("/.scope/notes.md"), "{stderr}");
    assert!(!stderr.contains("/AGENTS.md"), "{stderr}");
    assert!(
        !harness
            .take_log()
            .iter()
            .any(|entry| entry.starts_with("prepare")),
    );
}

#[test]
fn workspace_status_follows_go_packages_and_skips_ignored_files() {
    let harness = Harness::new();
    harness.commit(&[
        ("/.gitignore", Some("build/\n")),
        ("/go.mod", Some("module example.com/app\n\ngo 1.22\n")),
        ("/internal/keys/keys.go", Some("package keys\n")),
    ]);
    harness.clone_view("private", "private");
    let private = harness.dir("private");
    fs::create_dir_all(private.join("build")).unwrap();
    fs::write(
        private.join("build/out.ts"),
        "import '../internal/secret';\n",
    )
    .unwrap();
    fs::write(
        private.join("src/main.go"),
        "package main\n\nimport _ \"example.com/app/internal/keys\"\n",
    )
    .unwrap();

    let status = harness.run(&private, &["workspace", "status"]);

    assert_eq!(status["dependency_analysis"], "complete", "{status}");
    assert_eq!(status["dependency_leak_count"], 1, "{status}");
    assert_eq!(status["dependency_leaks"][0]["importer"], "/src/main.go");
    assert_eq!(
        status["dependency_leaks"][0]["target"],
        "/internal/keys/keys.go"
    );
}

#[test]
fn workspace_sync_applies_a_remote_delta_in_one_round_trip() {
    let harness = Harness::new();
    let private = harness.clone_private();
    fs::write(private.join("src/app.ts"), "local edit\n").unwrap();
    let untouched = fs::metadata(private.join("AGENTS.md"))
        .unwrap()
        .modified()
        .unwrap();
    {
        let mut repo = harness.repo.lock().unwrap();
        repo.commit(
            &[
                ("/README.md", Some("remote update\n")),
                ("/internal/new.ts", Some("export const fresh = 3;\n")),
                ("/docs/old.md", None),
            ],
            false,
        );
        repo.sync_objects.clear();
    }
    harness.take_log();

    let synced = harness.run(&private, &["workspace", "sync"]);
    assert_eq!(harness.take_log(), ["sync private"]);
    assert_eq!(synced["round_trips"], 1);
    assert_eq!(
        paths(&synced["written"]),
        ["/README.md", "/internal/new.ts"]
    );
    assert_eq!(paths(&synced["removed"]), ["/docs/old.md"]);
    assert_eq!(synced["objects_received"], 2);
    let mut sent = harness.repo.lock().unwrap().sync_objects.clone();
    sent.sort();
    let mut expected = vec![
        blob_id(b"remote update\n"),
        blob_id(b"export const fresh = 3;\n"),
    ];
    expected.sort();
    assert_eq!(sent, expected);
    assert_eq!(read(private.join("README.md")), "remote update\n");
    assert_eq!(
        read(private.join("internal/new.ts")),
        "export const fresh = 3;\n"
    );
    assert!(!private.join("docs").exists());
    assert_eq!(read(private.join("src/app.ts")), "local edit\n");
    assert_eq!(
        fs::metadata(private.join("AGENTS.md"))
            .unwrap()
            .modified()
            .unwrap(),
        untouched
    );
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["changes"].as_array().unwrap().len(), 1, "{status}");
    assert_eq!(status["frontier"], json!({"private": 2, "public": 2}));
}

#[test]
fn workspace_push_accepts_root_guidance_only_in_the_full_view() {
    let harness = Harness::new();
    let private = harness.clone_private();
    harness.run(
        &private,
        &["workspace", "add", "../public", "--view", "public"],
    );
    let public = private.parent().unwrap().join("public");
    let push = ["workspace", "push", "-m", "Update guidance"];
    fs::write(public.join("AGENTS.md"), "wrong view").unwrap();
    assert!(harness.failure(&public, &push).contains("/AGENTS.md"));
    fs::write(private.join("AGENTS.md"), "Review existing patterns").unwrap();
    harness.run(&private, &push);
    assert_eq!(
        harness.repo.lock().unwrap().content("/AGENTS.md").unwrap(),
        "Review existing patterns"
    );
}

#[test]
fn workspace_push_leaves_the_owner_check_for_agent_files_to_the_server() {
    let harness = Harness::serving(FakeRepo::default(), "private");
    harness.clone_view("private", "private");
    let private = harness.dir("private");
    let push = ["workspace", "push", "-m", "Import"];
    fs::write(private.join("CLAUDE.md"), "first").unwrap();
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["protected_paths"], json!([]));
    harness.run(&private, &push);
    let stored = || harness.repo.lock().unwrap().content("/CLAUDE.md");
    assert_eq!(stored().unwrap(), "first");
    fs::write(private.join("CLAUDE.md"), "second").unwrap();
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["protected_paths"], json!([]));
    harness.run(&private, &push);
    assert_eq!(stored().unwrap(), "second");

    fs::remove_file(private.join("CLAUDE.md")).unwrap();
    harness.run(&private, &push);
    assert_eq!(stored(), None);

    std::os::unix::fs::symlink("README.md", private.join("CLAUDE.md")).unwrap();
    let refused = harness.failure(&private, &push);
    assert!(
        refused.contains("local policy blocks this push"),
        "{refused}"
    );
}

#[test]
fn workspace_push_uploads_only_missing_objects() {
    let harness = Harness::new();
    let private = harness.clone_private();
    harness.run(
        &private,
        &["workspace", "add", "../public", "--view", "public"],
    );
    fs::write(private.join("README.md"), "pushed readme\n").unwrap();
    fs::write(private.join("src/copy.ts"), APP).unwrap();
    fs::remove_file(private.join("docs/old.md")).unwrap();
    harness.take_log();

    let pushed = harness.run(&private, &["workspace", "push", "-m", "update docs"]);
    assert_eq!(harness.take_log(), ["prepare private", "apply private"]);
    assert_eq!(pushed["operations"], 3);
    assert_eq!(
        pushed["uploaded_objects"],
        json!([blob_id(b"pushed readme\n").to_hex()])
    );
    assert_eq!(pushed["frontier"], json!({"private": 1, "public": 2}));
    {
        let repo = harness.repo.lock().unwrap();
        assert_eq!(repo.uploads, [blob_id(b"pushed readme\n")]);
        assert_eq!(repo.content("/README.md").unwrap(), "pushed readme\n");
        assert_eq!(repo.content("/src/copy.ts").unwrap(), APP);
        assert!(repo.content("/docs/old.md").is_none());
    }
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["clean"], true, "{status}");

    let public = harness.dir("public");
    let synced = harness.run(&public, &["workspace", "sync"]);
    assert_eq!(harness.take_log(), ["sync public"]);
    assert_eq!(synced["objects_received"], 0);
    assert_eq!(paths(&synced["written"]), ["/README.md", "/src/copy.ts"]);
    assert_eq!(paths(&synced["removed"]), ["/docs/old.md"]);
    assert_eq!(read(public.join("README.md")), "pushed readme\n");
}

#[test]
fn sync_catches_up_when_later_changes_rework_earlier_ones() {
    let harness = Harness::new();
    let private = harness.clone_private();
    harness.commit(&[
        ("/docs/old.md", None),
        ("/docs", Some("a file\n")),
        ("/README.md", Some("first\n")),
    ]);
    harness.commit(&[("/docs", None), ("/scratch.md", Some("scratch\n"))]);
    harness.commit(&[
        ("/docs/new.md", Some("a directory again\n")),
        ("/scratch.md", None),
        ("/README.md", Some("last\n")),
    ]);
    harness.take_log();

    let synced = harness.run(&private, &["workspace", "sync"]);
    assert_eq!(harness.take_log(), ["sync private"]);
    assert_eq!(paths(&synced["written"]), ["/README.md", "/docs/new.md"]);
    assert_eq!(paths(&synced["removed"]), ["/docs/old.md"]);
    assert_eq!(read(private.join("README.md")), "last\n");
    assert_eq!(read(private.join("docs/new.md")), "a directory again\n");
    assert!(!private.join("scratch.md").exists());
    harness.clone_view("fresh", "private");
    let zones = |root: &Path| {
        let marker: Value =
            serde_json::from_str(&read(root.join(".scope-workspace.json"))).unwrap();
        (marker["frontier"].clone(), marker["change_id"].clone())
    };
    assert_eq!(zones(&private), zones(&harness.dir("fresh")));
}

#[test]
fn pending_push_requires_explicit_abandonment_and_preserves_edits() {
    let harness = Harness::new();
    let private = harness.clone_private();
    fs::write(private.join("README.md"), "original push\n").unwrap();
    harness.repo.lock().unwrap().disconnect_after_apply = true;
    harness.failure(&private, &["workspace", "push", "-m", "original"]);
    fs::write(private.join("README.md"), "later edit\n").unwrap();
    harness.take_log();
    for args in [
        &["workspace", "abandon-push"][..],
        &["workspace", "sync"],
        &["request", "start", "separate"],
        &["request", "push"],
    ] {
        harness.failure(&private, args);
    }
    assert!(harness.take_log().is_empty());
    assert_eq!(
        harness.run(&private, &["workspace", "abandon-push", "--yes"])["abandoned"],
        true
    );
    assert_eq!(read(private.join("README.md")), "later edit\n");
    harness.failure(&private, &["workspace", "abandon-push", "--yes"]);
}

#[test]
fn workspace_push_recovers_after_disconnect_and_settles_the_installed_snapshot() {
    let harness = Harness::new();
    let private = harness.clone_private();
    harness.take_log();
    fs::write(private.join("README.md"), "original push\n").unwrap();
    {
        let mut repo = harness.repo.lock().unwrap();
        repo.commit(&[("/other.txt", Some("before\n"))], false);
        repo.disconnect_after_apply = true;
    }
    harness.failure(&private, &["workspace", "push", "-m", "original"]);
    assert_eq!(harness.take_log(), ["prepare private", "apply private"]);
    let lost_apply = harness.repo.lock().unwrap().lost_apply.take().unwrap();
    fs::write(private.join("README.md"), "later edit\n").unwrap();
    harness.failure(&private, &["workspace", "push", "-m", "later"]);
    assert_eq!(harness.take_log(), ["apply private"]);
    let receipt = lost_apply.1.clone();
    let latest = {
        let mut repo = harness.repo.lock().unwrap();
        repo.lost_apply = Some(lost_apply);
        repo.commit(&[("/other.txt", Some("after\n"))], false)
    };
    fs::write(private.join("other.txt"), "untracked edit\n").unwrap();
    harness.failure(&private, &["workspace", "push", "-m", "another message"]);
    assert_eq!(harness.take_log(), ["apply private", "sync private"]);
    assert_eq!(read(private.join("other.txt")), "untracked edit\n");
    fs::remove_file(private.join("other.txt")).unwrap();
    let recovered = harness.run(&private, &["workspace", "push", "-m", "finish"]);
    assert_eq!(harness.take_log(), ["sync private"]);
    assert_eq!(recovered["recovered"], true);
    assert_eq!(recovered["change_id"], json!(receipt.change_id));
    assert_eq!(recovered["frontier"], json!(receipt.frontier));
    assert_eq!(read(private.join("other.txt")), "after\n");
    assert_eq!(read(private.join("README.md")), "later edit\n");
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["change_id"], json!(latest));
    assert_eq!(status["frontier"], json!({"private": 1, "public": 4}));
    assert_eq!(status["changes"].as_array().unwrap().len(), 1);
    {
        let repo = harness.repo.lock().unwrap();
        assert_eq!(repo.uploads, [blob_id(b"original push\n")]);
        assert_eq!(repo.content("/README.md").unwrap(), "original push\n");
    }
    harness.run(&private, &["workspace", "push", "-m", "later"]);
    assert_eq!(harness.take_log(), ["prepare private", "apply private"]);
}

#[test]
fn workspace_push_refreshes_an_untouched_zone_below_the_history_floor() {
    let harness = Harness::new();
    let private = harness.clone_private();
    harness.take_log();
    {
        let mut repo = harness.repo.lock().unwrap();
        repo.commit(&[("/README.md", Some("shared change\n"))], false);
        repo.public_floor = 1;
    }
    fs::write(private.join("internal/secret.ts"), "private edit\n").unwrap();
    let pushed = harness.run(&private, &["workspace", "push", "-m", "private edit"]);
    assert_eq!(
        harness.take_log(),
        [
            "prepare private",
            "apply private",
            "sync private",
            "open private",
            "objects private 1"
        ]
    );
    assert_eq!(read(private.join("README.md")), "shared change\n");
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["clean"], true);
    assert_eq!(status["frontier"], pushed["frontier"]);
}

#[test]
fn workspace_push_installs_changes_already_synced_by_another_view() {
    let harness = Harness::new();
    let private = harness.clone_private();
    harness.run(
        &private,
        &["workspace", "add", "../public", "--view", "public"],
    );
    harness.commit(&[("/README.md", Some("shared change\n"))]);
    harness.run(&harness.dir("public"), &["workspace", "sync"]);
    fs::write(private.join("internal/secret.ts"), "private edit\n").unwrap();
    let pushed = harness.run(&private, &["workspace", "push", "-m", "private edit"]);
    assert_eq!(read(private.join("README.md")), "shared change\n");
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["clean"], true);
    assert_eq!(status["change_id"], pushed["change_id"]);
    assert_eq!(status["frontier"], pushed["frontier"]);
}
