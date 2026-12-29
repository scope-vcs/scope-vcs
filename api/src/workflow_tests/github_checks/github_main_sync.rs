use super::super::fake_github::{github_api, github_json};
use super::super::native_vcs::{
    member, native_with,
    requests::{changed_paths, paths, repo_uri, revision},
};
use super::*;
use crate::{git::command::git_command_output_with_timeout, runtime_budgets::RuntimeBudgets};
use scope_domain::{
    github::main_sync::{
        GITHUB_LFS_UNCHECKED_MESSAGE, GITHUB_MAIN_LFS_MESSAGE,
        GITHUB_MAIN_SYNC_UNAUTHORIZED_MESSAGE,
    },
    requests::RequestState,
};
use scope_postgres::db::{
    GitHubMainClaim, GitHubMainLanding, NativeAnchorScope, NativeCommit, NativeZoneCommit,
};
use serde_json::{Value, json};
use std::time::Duration;

mod agent_files;
mod overlaps;

struct Synced {
    native: Native,
    state: AppState,
    fake: Arc<FakeGitHub>,
    github: tempfile::TempDir,
}

const FILE: &str = "one\ntwo\nthree\nfour\nfive\n";

impl Synced {
    async fn empty() -> Self {
        let mut native = native_with(RepoLifecycleState::AwaitingFirstPush).await;
        let fake = connect_github(&mut native.state, &[]).await;
        native.app = router(native.state.clone());
        let github = tempfile::tempdir().unwrap();
        let init = ["init", "--quiet", "-b", "main", "."];
        run_git(Some(github.path()), &init, "init the GitHub checkout").unwrap();
        let filter = ["config", "uploadpack.allowFilter", "true"];
        run_git(Some(&fake.repository_path()), &filter, "filter like GitHub").unwrap();
        Self {
            state: native.state.clone(),
            native,
            fake,
            github,
        }
    }

    async fn imported() -> Self {
        let synced = Self::empty().await;
        synced.commit("first", &[("a.txt", "old\n")]);
        let dropped = ("dropped.txt", "dropped\n");
        synced.commit(
            "second",
            &[("a.txt", FILE), ("secret/key.txt", "key\n"), dropped],
        );
        synced.push();
        synced.enable(true).await;
        assert_eq!(synced.sync().await, Value::Null);
        synced
    }

    async fn enable(&self, enabled: bool) {
        let body = Some(json!({ "enabled": enabled }));
        github_api(&self.state, "PUT", "/main-sync", &bearer_header(), body)
            .ok()
            .await;
    }

    fn commit(&self, message: &str, files: &[(&str, &str)]) -> String {
        for (path, contents) in files {
            let path = self.github.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        self.git(&["add", "-A"]);
        self.git(&[
            "-c",
            "user.name=Ada Lovelace",
            "-c",
            "user.email=ada@example.test",
            "commit",
            "--allow-empty",
            "-m",
            message,
        ]);
        git_head_oid(self.github.path())
    }

    fn git(&self, args: &[&str]) {
        run_git(Some(self.github.path()), args, "edit the GitHub checkout").unwrap();
    }

    fn push(&self) -> String {
        let remote = self.fake.repository_path();
        self.git(&[
            "push",
            "--force",
            "--no-verify",
            remote.to_str().unwrap(),
            "HEAD:refs/heads/main",
        ]);
        self.main()
    }

    fn pull(&self) {
        let remote = self.fake.repository_path();
        self.git(&["fetch", remote.to_str().unwrap(), "main"]);
        self.git(&["reset", "--hard", "FETCH_HEAD"]);
    }

    fn main(&self) -> String {
        self.fake.branch_head("main").unwrap()
    }

    fn parents(&self, name: &str) -> usize {
        let args = ["rev-list", "--parents", "--max-count=1", name];
        let listed = git_stdout_text(&self.fake.repository_path(), &args, "list parents");
        listed.unwrap().split_whitespace().count() - 1
    }

    fn revision(&self, name: &str) -> String {
        let args = ["rev-parse", "--verify", name];
        let oid = crate::git::command::git_stdout_text(&self.fake.repository_path(), &args, "read");
        oid.unwrap().trim().to_string()
    }

    fn assert_fast_forwarded_from(&self, old: &str) {
        let args = ["merge-base", "--is-ancestor", old, "main"];
        run_git(Some(&self.fake.repository_path()), &args, "fast-forward").unwrap();
    }

    async fn notify(&self) {
        let body =
            json!({ "ref": "refs/heads/main", "repository": { "id": GITHUB_REPOSITORY_ID } });
        let delivered = webhook(&self.state, "push", body, WEBHOOK_SECRET).await;
        assert_eq!(delivered.status(), StatusCode::NO_CONTENT);
    }

    async fn sync(&self) -> Value {
        self.sync_at(unix_now()).await
    }

    async fn sync_at(&self, now_unix: u64) -> Value {
        github::main_sync::sync_due_github_main(&self.state, now_unix)
            .await
            .unwrap();
        self.status().await["error"].clone()
    }

    async fn notified_sync(&self) -> Value {
        self.notify().await;
        self.sync().await
    }

    async fn sql(&self, query: &str) {
        let db = self.state.metadata.admin();
        db.execute_for_tests(query).await.unwrap();
    }

    async fn status(&self) -> Value {
        github_json(&self.state, "GET", "").await["connection"]["main_sync"].clone()
    }

    async fn publish(&self) {
        push_pass(&self.state, unix_now()).await;
    }

    async fn scope_push(&self, path: &str, contents: &str) {
        let files = [(path, contents.as_bytes())];
        self.native.push_files("private", &owner(), &files).await;
    }

    async fn scope_file(&self, path: &str) -> Option<String> {
        let contents = self.native.main_file(path).await?;
        Some(String::from_utf8(contents).unwrap())
    }

    async fn history(&self, bearer: &str, view: &str) -> Vec<(String, Value)> {
        let uri = repo_uri(&format!("history?view={view}"));
        let page = self.native.json_ok("GET", &uri, bearer, None).await;
        let entries = page["entries"].as_array().unwrap().iter();
        entries
            .map(|entry| {
                let message = entry["message"].as_str().unwrap();
                (message.trim().to_string(), entry["author"].clone())
            })
            .collect()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_imported_repository_keeps_its_history_and_syncs_both_ways() {
    let synced = Synced::imported().await;
    let imported = synced.main();
    assert_eq!(synced.scope_file("/a.txt").await.as_deref(), Some(FILE));
    assert_eq!(synced.history(&owner(), "private").await.len(), 1);
    let record = synced.state.metadata.repositories();
    let record = record
        .repository_record(TEST_REPO_ID)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.lifecycle_state, RepoLifecycleState::Ready);

    synced.publish().await;
    assert_eq!(synced.main(), imported);
    synced.scope_push("/scope.txt", "from Scope\n").await;
    synced.publish().await;
    assert_eq!(synced.revision("main^"), imported);
    let scope_main = native_main_oid(&synced.state).await;
    assert_eq!(synced.notified_sync().await, Value::Null);
    assert_eq!(native_main_oid(&synced.state).await, scope_main);

    synced.pull();
    synced.commit(
        "Change both",
        &[("a.txt", "new\n"), ("secret/key.txt", "rotated\n")],
    );
    synced.commit("Only public", &[("b.txt", "b\n")]);
    let pushed = synced.push();
    synced.notify().await;
    assert_eq!(synced.notified_sync().await, Value::Null);
    synced.publish().await;
    assert_eq!(synced.notified_sync().await, Value::Null);
    assert_eq!(synced.main(), pushed);
    let ada = json!("Ada Lovelace (GitHub)");
    let history = synced.history(&owner(), "private").await;
    assert_eq!(history.len(), 4);
    assert_eq!(history[0], ("Only public".to_string(), ada.clone()));
    assert_eq!(history[1], ("Change both".to_string(), ada.clone()));
    let public = synced.history(&member(), "public").await;
    assert_eq!(public[0], ("Only public".to_string(), ada));
    assert_ne!(public[1].0, "Change both");
    assert_eq!(public[1].1, Value::Null);

    synced.commit("Nothing changed", &[]);
    let empty = synced.push();
    assert_eq!(synced.notified_sync().await, Value::Null);
    synced.scope_push("/scope.txt", "again\n").await;
    synced.publish().await;
    assert_eq!(synced.revision("main^"), empty);

    synced.enable(false).await;
    synced.pull();
    synced.commit("Not synced", &[("a.txt", "ignored\n")]);
    synced.push();
    synced.notified_sync().await;
    assert_eq!(synced.scope_file("/a.txt").await.as_deref(), Some("new\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_import_brings_agent_files_in_but_later_changes_to_them_pause_syncing() {
    let synced = Synced::empty().await;
    let rules = ("CLAUDE.md", "one\n");
    synced.commit("first", &[("a.txt", FILE), rules]);
    let imported = synced.push();
    synced.enable(true).await;
    assert_eq!(synced.sync().await, Value::Null);
    let stored = async || synced.scope_file("/CLAUDE.md").await;
    assert_eq!(stored().await.as_deref(), Some("one\n"));
    synced.publish().await;
    assert_eq!(synced.main(), imported);
    synced.scope_push("/b.txt", "from Scope\n").await;
    synced.publish().await;
    assert_eq!(
        synced.revision("main:CLAUDE.md"),
        synced.revision(&format!("{imported}:CLAUDE.md"))
    );
    assert_eq!(synced.notified_sync().await, Value::Null);

    synced.pull();
    synced.commit("rules", &[("CLAUDE.md", "two\n")]);
    synced.push();
    let paused = synced.notified_sync().await.to_string();
    assert!(
        paused.contains("/CLAUDE.md guides coding agents"),
        "{paused}"
    );
    assert_eq!(stored().await.as_deref(), Some("one\n"));
    let github = synced.main();
    synced.scope_push("/d.txt", "d\n").await;
    synced.publish().await;
    assert_eq!(synced.main(), github);
    synced.commit("back", &[rules, ("c.txt", "c\n")]);
    synced.push();
    assert_eq!(synced.notified_sync().await, Value::Null);
    assert_eq!(synced.scope_file("/c.txt").await.as_deref(), Some("c\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changes_on_both_sides_merge_without_rewriting_github() {
    let synced = Synced::imported().await;
    synced
        .scope_push("/a.txt", &FILE.replace("five", "FIVE"))
        .await;
    synced.commit("Top line", &[("a.txt", &FILE.replace("one", "ONE"))]);
    let first = synced.push();
    synced.publish().await;
    assert_eq!(synced.main(), first);

    assert_eq!(synced.sync().await, Value::Null);
    let merged = FILE.replace("one", "ONE").replace("five", "FIVE");
    assert_eq!(synced.scope_file("/a.txt").await, Some(merged.clone()));
    synced.commit("Undo the top line", &[("a.txt", FILE)]);
    let second = synced.push();
    synced.publish().await;
    assert_eq!(synced.main(), second);

    assert_eq!(synced.sync().await, Value::Null);
    synced.publish().await;
    let merged = FILE.replace("five", "FIVE");
    synced.assert_fast_forwarded_from(&second);
    assert_eq!(synced.revision("main^2"), second);
    assert_eq!(synced.revision("main^^2"), first);
    assert_eq!(github_file(&synced.fake, "main", "a.txt"), Some(merged));
    let entries = synced.history(&owner(), "private").await.len();
    assert_eq!(synced.notified_sync().await, Value::Null);
    assert_eq!(synced.history(&owner(), "private").await.len(), entries);

    synced.pull();
    synced.scope_push("/same.txt", "same\n").await;
    synced.commit("Same change", &[("same.txt", "same\n")]);
    let same = synced.push();
    assert_eq!(synced.notified_sync().await, Value::Null);
    synced.publish().await;
    synced.assert_fast_forwarded_from(&same);
    assert_eq!(synced.history(&owner(), "private").await.len(), entries + 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_small_git_push_reaches_github_alike_with_and_without_a_repository() {
    let mut reached = Vec::new();
    for builds_a_repository in [false, true] {
        let synced = Synced::imported().await;
        let bridge = ViewRepo::serve(Native::of(synced.state.clone())).await;
        bridge.clone_ok("private", Some(&owner()), "work").await;
        synced.commit("Top line", &[("a.txt", &FILE.replace("one", "ONE"))]);
        let github = synced.push();
        assert_eq!(synced.notified_sync().await, Value::Null);
        bridge.pull("work", &owner()).await;
        let merged = FILE.replace("one", "ONE").replace("five", "FIVE");
        let files = [("a.txt", merged.as_str()), ("secret/key.txt", "new\n")];
        bridge.commit("work", &files, "Bottom line").await;
        let server = if builds_a_repository {
            let mut state = synced.state.clone();
            state.main_trees = Arc::default();
            ViewRepo::serve(Native::of(state)).await
        } else {
            bridge.without_repositories().await
        };
        let push = ["push", &server.url("private"), "HEAD:refs/heads/main"];
        bridge.ok("work", Some(&owner()), &push).await;
        synced.publish().await;
        synced.assert_fast_forwarded_from(&github);
        for (path, contents) in files {
            let published = github_file(&synced.fake, "main", path);
            assert_eq!(published.as_deref(), Some(contents), "{path}");
        }
        assert_eq!(synced.notified_sync().await, Value::Null);
        reached.push((
            synced.revision("main^{tree}"),
            synced.parents("main"),
            synced.history(&owner(), "private").await,
            synced.history(&member(), "public").await,
        ));
    }
    assert_eq!(reached[0], reached[1]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conflicting_changes_wait_for_one_scope_request() {
    let synced = Synced::imported().await;
    synced
        .scope_push("/a.txt", &FILE.replace("one", "scope"))
        .await;
    synced.scope_push("/dropped.txt", "kept by Scope\n").await;
    fs::remove_file(synced.github.path().join("dropped.txt")).unwrap();
    synced.commit("Conflicts", &[("a.txt", &FILE.replace("one", "github"))]);
    let github = synced.push();
    let error = synced.notified_sync().await;
    assert!(error.as_str().unwrap().contains("a.txt"), "{error}");
    let status = synced.status().await;
    let request_id = status["conflict_request_id"].as_str().unwrap().to_string();
    let scope_text = FILE.replace("one", "scope");
    assert_eq!(synced.scope_file("/a.txt").await, Some(scope_text));

    let crashed =
        format!("UPDATE scope_requests SET submitted_at_unix = NULL WHERE id = '{request_id}'");
    synced.sql(&crashed).await;
    synced.publish().await;
    assert_eq!(synced.main(), github);
    synced.notified_sync().await;
    assert_eq!(synced.status().await["conflict_request_id"], request_id);
    let request = stored_request(&synced.state, &request_id).await;
    assert_eq!(request.state(), RequestState::Open);
    let (refused, _) = synced.native.merge_request(&request_id).await;
    assert_eq!(refused, StatusCode::CONFLICT);
    let changes = synced.native.changes(&owner(), &request_id, "").await;
    assert_eq!(changed_paths(&changes), ["a.txt", "dropped.txt"]);

    let resolved = FILE.replace("one", "scope and github");
    let ops = vec![upsert("/a.txt", resolved.as_bytes())];
    let resolution = revision(ops, vec![upload(resolved.as_bytes())]);
    let native = &synced.native;
    native
        .revise("private", &owner(), &request_id, &resolution)
        .await;
    let (merged, body) = native.merge_request(&request_id).await;
    assert_eq!(merged, StatusCode::OK, "{body}");
    synced.publish().await;
    synced.assert_fast_forwarded_from(&github);
    assert_eq!(github_file(&synced.fake, "main", "a.txt"), Some(resolved));
    assert_eq!(synced.sync().await, Value::Null);
    assert_eq!(synced.status().await["conflict_request_id"], Value::Null);
    let request = stored_request(&synced.state, &request_id).await;
    assert_eq!(request.state(), RequestState::Merged);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn syncing_pauses_instead_of_guessing_and_recovers_when_the_files_match() {
    let synced = Synced::empty().await;
    synced.enable(true).await;
    assert!(synced.sync().await.is_string());
    synced.commit("unrelated", &[("a.txt", "GitHub\n")]);
    synced.push();
    synced.scope_push("/a.txt", "Scope\n").await;
    assert!(synced.notified_sync().await.is_string());
    assert_eq!(
        synced.scope_file("/a.txt").await.as_deref(),
        Some("Scope\n")
    );

    synced.commit("match", &[("a.txt", "Scope\n")]);
    let matched = synced.push();
    assert_eq!(synced.notified_sync().await, Value::Null);
    synced.scope_push("/b.txt", "b\n").await;
    synced.publish().await;
    assert_eq!(synced.revision("main^"), matched);

    synced.git(&["checkout", "--quiet", "--orphan", "rewritten"]);
    synced.commit("rewritten", &[("a.txt", "lost history\n")]);
    let rewritten = synced.push();
    assert!(synced.notified_sync().await.is_string());
    synced.scope_push("/b.txt", "kept\n").await;
    synced.publish().await;
    assert_eq!(synced.main(), rewritten);
    assert_eq!(
        synced.scope_file("/a.txt").await.as_deref(),
        Some("Scope\n")
    );
    synced.commit("restored", &[("a.txt", "Scope\n"), ("b.txt", "kept\n")]);
    let restored = synced.push();
    assert_eq!(synced.notified_sync().await, Value::Null);
    synced.scope_push("/b.txt", "after\n").await;
    synced.publish().await;
    assert_eq!(synced.revision("main^"), restored);

    let revoke = "UPDATE scope_github_main_syncs SET enabled_by_user_id = \
        (SELECT user_id FROM scope_repository_members LIMIT 1)";
    synced.sql(revoke).await;
    synced.pull();
    synced.commit("unauthorized", &[("a.txt", "unauthorized\n")]);
    synced.push();
    assert_eq!(
        synced.notified_sync().await,
        GITHUB_MAIN_SYNC_UNAUTHORIZED_MESSAGE
    );
    assert_eq!(
        synced.scope_file("/a.txt").await.as_deref(),
        Some("Scope\n")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn syncing_continues_after_files_change_visibility() {
    let synced = Synced::imported().await;
    set_test_file_zones(
        &synced.state,
        &[("/secret/**", "public"), ("/a.txt", "private")],
    )
    .await;
    synced.commit(
        "After the change",
        &[("a.txt", "hidden now\n"), ("secret/key.txt", "open\n")],
    );
    let github = synced.push();
    assert_eq!(synced.notified_sync().await, Value::Null);
    synced.publish().await;
    synced.assert_fast_forwarded_from(&github);
    let public = repo_uri("files?view=public");
    let public = synced.native.json_ok("GET", &public, &member(), None).await;
    assert_eq!(paths(&public), ["/dropped.txt", "/secret/key.txt"]);
    let published = synced.main();
    synced.scope_push("/b.txt", "b\n").await;
    synced.publish().await;
    assert_eq!(synced.revision("main^"), published);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stale_sync_cannot_land_over_newer_scope_work() {
    let synced = Synced::imported().await;
    let store = synced.state.metadata.native_vcs();
    let repositories = synced.state.metadata.repositories();
    let record = repositories.repository_record(TEST_REPO_ID).await;
    let record = record.unwrap().unwrap();
    let repo = find_repo(&synced.state, TEST_REPO_OWNER, TEST_REPO_NAME).await;
    let config = repo.unwrap().repo_config;
    let before = store.main_state(TEST_REPO_ID).await.unwrap().unwrap();
    synced.scope_push("/newer.txt", "newer\n").await;
    let after = store.main_state(TEST_REPO_ID).await.unwrap().unwrap();
    let commit = NativeCommit {
        repo_id: TEST_REPO_ID.to_string(),
        incarnation_id: record.incarnation_id.clone(),
        policy_digest: scope_vcs::policy_digest(&config),
        repo_config: config,
        change_id: scope_vcs::ChangeId::random().unwrap(),
        author_id: test_owner_id(),
        message: "stale".to_string(),
        occurred_at_unix: 1,
        zones: vec![NativeZoneCommit {
            zone: zone("public"),
            expected_head: after.zone_seqs[&zone("public")],
            history_base_seq: None,
            ops: vec![scope_vcs::DeltaOp::Delete {
                path: ScopePath::parse("/a.txt").unwrap(),
            }],
        }],
        slabs: Vec::new(),
        objects: Vec::new(),
    };
    synced.notify().await;
    let now = unix_now();
    let claimed = repositories.claim_due_github_main_sync("current", now, now + 600);
    assert!(claimed.await.unwrap().is_some());
    let claim = |claim_token| GitHubMainClaim {
        repo_id: TEST_REPO_ID,
        incarnation_id: &record.incarnation_id,
        github_repository_id: GITHUB_REPOSITORY_ID,
        claim_token,
    };
    let landing = GitHubMainLanding::MergeParent {
        git_oid: &"a".repeat(40),
    };
    let stale = store.commit_github_main(claim("current"), &commit, &before.zone_seqs, landing);
    assert!(stale.await.is_err());
    let lost = store.commit_github_main(claim("lapsed"), &commit, &after.zone_seqs, landing);
    assert_eq!(lost.await.unwrap(), None);
    assert_eq!(
        store.main_state(TEST_REPO_ID).await.unwrap().unwrap(),
        after
    );
    let target = claim("current").target(NativeAnchorScope::GitHub(GITHUB_REPOSITORY_ID));
    let anchors = store.git_anchors(target, Default::default()).await.unwrap();
    assert_eq!(anchors.chain[0].git_oid, synced.main());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_github_revert_survives_a_publication_that_was_never_recorded() {
    let synced = Synced::imported().await;
    synced.scope_push("/a.txt", "published\n").await;
    synced.publish().await;
    let published = synced.main();
    let forget = format!("DELETE FROM scope_vcs_github_commits WHERE git_oid = '{published}'");
    synced.sql(&forget).await;
    synced.pull();
    synced.commit("Revert", &[("a.txt", FILE)]);
    let reverted = synced.push();
    assert_eq!(synced.notified_sync().await, Value::Null);
    synced.publish().await;
    assert_eq!(synced.main(), reverted);
    assert_eq!(synced.scope_file("/a.txt").await.as_deref(), Some(FILE));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn syncing_follows_a_renamed_repository_and_stops_when_it_turns_public() {
    let synced = Synced::imported().await;
    synced.commit("Someone else's repository", &[("a.txt", "impostor\n")]);
    synced.push();
    synced.git(&["reset", "--hard", "HEAD^"]);
    synced.commit("Renamed", &[("a.txt", "renamed\n")]);
    synced.fake.create_repository("octo/renamed");
    let renamed = synced.fake.repository_path_of("octo/renamed");
    synced.git(&["push", renamed.to_str().unwrap(), "HEAD:refs/heads/main"]);
    let edit = |field: &str, value: Value| {
        let mut repositories = synced.fake.installation_repositories.lock().unwrap();
        repositories[0].1[field] = value;
    };
    edit("full_name", json!("octo/renamed"));
    assert_eq!(synced.notified_sync().await, Value::Null);
    assert_eq!(
        synced.scope_file("/a.txt").await.as_deref(),
        Some("renamed\n")
    );

    synced.commit("Public now", &[("a.txt", "public\n")]);
    synced.git(&["push", renamed.to_str().unwrap(), "HEAD:refs/heads/main"]);
    edit("private", json!(false));
    synced.notified_sync().await;
    assert_eq!(synced.status().await, Value::Null);
    assert_eq!(
        synced.scope_file("/a.txt").await.as_deref(),
        Some("renamed\n")
    );
}

async fn with_rewritten_history(old: &str, rule: (&str, &str)) -> (Synced, usize) {
    let synced = Synced::imported().await;
    synced.scope_push(old, "old\n").await;
    let delete = scope_vcs::DeltaOp::Delete {
        path: ScopePath::parse(old).unwrap(),
    };
    let native = &synced.native;
    native
        .push("private", &owner(), &[delete], Vec::new())
        .await;
    synced.publish().await;
    synced.scope_push("/scope.txt", "unpublished\n").await;
    set_test_file_zones(&synced.state, &[("/secret/**", "private"), rule]).await;
    let repositories = synced.state.metadata.repositories();
    let record = repositories.repository_record(TEST_REPO_ID).await;
    let record = record.unwrap().unwrap();
    let exported =
        crate::vcs::github_export::export_main(&synced.state, &record, GITHUB_REPOSITORY_ID);
    let states = exported.await.unwrap().main_states;
    let shared = states
        .windows(2)
        .filter(|pair| pair[0].2 == pair[1].2)
        .count();
    synced.pull();
    (synced, shared)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unpublished_scope_work_survives_a_change_that_only_rewrites_history() {
    let (synced, _) = with_rewritten_history("/old.txt", ("/old.txt", "private")).await;
    synced.commit("From GitHub", &[("b.txt", "b\n")]);
    let github = synced.push();
    assert_eq!(synced.notified_sync().await, Value::Null);
    synced.publish().await;
    synced.assert_fast_forwarded_from(&github);
    let connection = github_json(&synced.state, "GET", "").await["connection"].clone();
    let latest = &connection["main_publication"]["latest"];
    assert_eq!(latest["state"], "succeeded", "{latest}");
    let published = github_file(&synced.fake, "main", "scope.txt");
    assert_eq!(published.as_deref(), Some("unpublished\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn states_sharing_a_commit_still_publish_the_merged_github_commit() {
    let old = "/secret/old.txt";
    let (synced, shared) = with_rewritten_history(old, (old, "public")).await;
    assert_eq!(shared, 1);
    synced.commit("Same change", &[("scope.txt", "unpublished\n")]);
    let github = synced.push();
    assert_eq!(synced.notified_sync().await, Value::Null);
    synced.publish().await;
    assert_eq!(synced.revision("main^2"), github);
    synced.scope_push("/b.txt", "b\n").await;
    synced.publish().await;
    assert_eq!(synced.parents("main"), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conflict_right_after_a_history_change_opens_a_request() {
    let old = "/secret/old.txt";
    let (synced, shared) = with_rewritten_history(old, (old, "public")).await;
    assert_eq!(shared, 1);
    synced.publish().await;
    synced.pull();
    let scope = FILE.replace("one", "scope");
    synced.scope_push("/a.txt", &scope).await;
    synced.commit("Conflicts", &[("a.txt", &FILE.replace("one", "github"))]);
    synced.push();
    let error = synced.notified_sync().await;
    let status = synced.status().await;
    assert!(status["conflict_request_id"].is_string(), "{error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_push_larger_than_one_turn_is_brought_in_completely() {
    let synced = Synced::imported().await;
    for index in 0..100 {
        synced.commit(&format!("Empty {index}"), &[]);
    }
    synced.commit("Last", &[("last.txt", "last\n")]);
    synced.push();
    synced.notify().await;
    synced
        .sql("UPDATE scope_github_main_syncs SET next_attempt_at_unix = 0")
        .await;
    assert_eq!(synced.sync_at(unix_now() - 1).await, Value::Null);
    assert_eq!(synced.scope_file("/last.txt").await, None);
    assert_eq!(synced.sync().await, Value::Null);
    assert_eq!(
        synced.scope_file("/last.txt").await.as_deref(),
        Some("last\n")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conflict_request_includes_a_revert_of_an_unpublished_merge() {
    let synced = Synced::imported().await;
    synced.scope_push("/scope.txt", "scope\n").await;
    synced.commit("Change", &[("a.txt", &FILE.replace("one", "github"))]);
    synced.push();
    assert_eq!(synced.notified_sync().await, Value::Null);
    synced
        .scope_push("/a.txt", &FILE.replace("one", "scope"))
        .await;
    synced.commit("Revert", &[("a.txt", FILE)]);
    synced.push();
    assert!(synced.notified_sync().await.is_string());
    let request_id = synced.status().await["conflict_request_id"].clone();
    let request_id = request_id.as_str().unwrap();
    let changes = synced.native.changes(&owner(), request_id, "").await;
    assert_eq!(changed_paths(&changes), ["a.txt"]);
    let (refused, _) = synced.native.merge_request(request_id).await;
    assert_eq!(refused, StatusCode::CONFLICT);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_conflict_request_follows_github_to_its_newest_commit() {
    let synced = Synced::imported().await;
    synced
        .scope_push("/a.txt", &FILE.replace("one", "scope"))
        .await;
    let first = synced.commit("Conflicts", &[("a.txt", &FILE.replace("one", "github"))]);
    let native = &synced.native;
    let request_id = native
        .start_request_id(&owner(), "interrupted", "private")
        .await;
    let bind = format!(
        "INSERT INTO scope_github_main_merges (repo_id, github_repository_id, git_oid, request_id)
         VALUES ('{TEST_REPO_ID}', {GITHUB_REPOSITORY_ID}, '{first}', '{request_id}')"
    );
    synced.sql(&bind).await;
    synced.commit("Newer", &[("b.txt", "b\n")]);
    let newest = synced.push();
    assert!(synced.notified_sync().await.is_string());
    assert_eq!(synced.status().await["conflict_request_id"], request_id);
    let resolved = FILE.replace("one", "both");
    let files = [
        ("/a.txt", resolved.as_bytes()),
        ("/b.txt", b"b\n".as_slice()),
    ];
    native
        .revise_files(("private", &owner()), &request_id, &files)
        .await;
    let (merged, body) = native.merge_request(&request_id).await;
    assert_eq!(merged, StatusCode::OK, "{body}");
    synced.publish().await;
    synced.assert_fast_forwarded_from(&newest);
    assert_eq!(github_file(&synced.fake, "main", "a.txt"), Some(resolved));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn github_can_conflict_again_while_a_conflict_request_is_open() {
    let synced = Synced::imported().await;
    let native = &synced.native;
    let resolve = async |text: &str| {
        let status = synced.status().await;
        let id = status["conflict_request_id"].as_str().unwrap().to_string();
        let resolved = FILE.replace("one", text);
        let ops = vec![upsert("/a.txt", resolved.as_bytes())];
        let resolution = revision(ops, vec![upload(resolved.as_bytes())]);
        native.revise("private", &owner(), &id, &resolution).await;
        let (merged, body) = native.merge_request(&id).await;
        assert_eq!(merged, StatusCode::OK, "{body}");
        id
    };
    synced
        .scope_push("/a.txt", &FILE.replace("one", "scope"))
        .await;
    synced.commit("First", &[("a.txt", &FILE.replace("one", "first"))]);
    synced.push();
    assert!(synced.notified_sync().await.is_string());
    synced.commit("Second", &[("a.txt", &FILE.replace("one", "second"))]);
    let second = synced.push();
    let first_request = resolve("scope and first").await;
    assert!(synced.notified_sync().await.is_string());
    assert_ne!(resolve("all three").await, first_request);
    synced.publish().await;
    synced.assert_fast_forwarded_from(&second);
    let published = github_file(&synced.fake, "main", "a.txt");
    assert_eq!(published, Some(FILE.replace("one", "all three")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn publishing_does_not_restore_commits_github_main_dropped() {
    let synced = Synced::imported().await;
    let imported = synced.main();
    synced.scope_push("/a.txt", "dropped on GitHub\n").await;
    synced.publish().await;
    assert_ne!(synced.main(), imported);
    assert_eq!(synced.push(), imported);
    synced.scope_push("/b.txt", "b\n").await;
    synced.publish().await;
    assert_eq!(synced.main(), imported);
    assert!(synced.sync().await.is_string());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn syncing_pauses_when_github_starts_using_lfs() {
    let synced = Synced::imported().await;
    let attributes = "*.bin filter=lfs diff=lfs merge=lfs -text\n";
    synced.commit(
        "Use LFS",
        &[(".gitattributes", attributes), ("b.txt", "b\n")],
    );
    synced.push();
    assert_eq!(synced.notified_sync().await, GITHUB_MAIN_LFS_MESSAGE);
    assert_eq!(synced.scope_file("/b.txt").await, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unfinished_lfs_check_is_named_and_tried_again() {
    let mut synced = Synced::imported().await;
    synced.commit("More", &[("b.txt", "b\n")]);
    synced.push();
    let usual = synced.state.runtime_budgets.clone();
    let hurried = RuntimeBudgets::with_lfs_search_timeout(Duration::ZERO);
    synced.state.runtime_budgets = Arc::new(hurried);
    let unfinished = synced.notified_sync().await.to_string();
    assert!(
        unfinished.contains(GITHUB_LFS_UNCHECKED_MESSAGE),
        "{unfinished}"
    );
    assert_eq!(synced.status().await["state"], "queued");
    assert_eq!(synced.scope_file("/b.txt").await, None);

    synced.state.runtime_budgets = usual;
    let retried_at = unix_now() + 60;
    assert_eq!(synced.sync_at(retried_at).await, Value::Null);
    assert_eq!(synced.scope_file("/b.txt").await.as_deref(), Some("b\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn syncing_pauses_when_one_github_change_covers_too_many_files() {
    let synced = Synced::imported().await;
    let write = |args: &[&str], input: String| {
        let mut command = std::process::Command::new("git");
        command.arg("-C").arg(synced.github.path()).args(args);
        let written = git_command_output_with_timeout(
            &mut command,
            Some(input.into_bytes()),
            Duration::from_secs(30),
        );
        String::from_utf8(written.unwrap())
            .unwrap()
            .trim()
            .to_string()
    };
    let folder = |entry: &str, names: usize| {
        let lines = (0..names).map(|name| format!("{entry}\t{name}\n"));
        let tree = write(&["mktree"], lines.collect());
        format!("040000 tree {tree}")
    };
    let file = write(&["hash-object", "-w", "--stdin"], "x".to_string());
    let many = folder(&folder(&format!("100644 blob {file}"), 1_000), 101);
    let main = synced.main();
    for scope_changed in [false, true] {
        if scope_changed {
            synced.scope_push("/scope.txt", "scope\n").await;
        }
        let kept = write(&["ls-tree", &main], String::new());
        let tree = write(&["mktree"], format!("{kept}\n{many}\tmany\n"));
        let tip = write(
            &[
                "-c",
                "user.name=Ada",
                "-c",
                "user.email=ada@example.test",
                "commit-tree",
                &tree,
                "-p",
                &main,
                "-m",
                "Many",
            ],
            String::new(),
        );
        synced.git(&["update-ref", "refs/heads/main", &tip]);
        synced.push();
        let paused = synced.notified_sync().await;
        assert!(
            paused.to_string().contains("at most 100000 files"),
            "{paused}"
        );
        assert_eq!(synced.scope_file("/a.txt").await.as_deref(), Some(FILE));
        assert_eq!(synced.scope_file("/many/0/0").await, None);
    }
    synced.git(&["update-ref", "refs/heads/main", &main]);
    synced.commit("Fewer", &[("fewer.txt", "fewer\n")]);
    synced.push();
    assert_eq!(synced.notified_sync().await, Value::Null);
    let fewer = synced.scope_file("/fewer.txt").await;
    assert_eq!(fewer.as_deref(), Some("fewer\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_conflict_never_hides_a_file_github_reverted() {
    let synced = Synced::imported().await;
    let native = &synced.native;
    synced
        .scope_push("/a.txt", &FILE.replace("one", "scope"))
        .await;
    let first = FILE.replace("one", "first");
    synced.commit("First", &[("a.txt", &first), ("dropped.txt", "changed\n")]);
    synced.push();
    assert!(synced.notified_sync().await.is_string());
    let status = synced.status().await;
    let request_id = status["conflict_request_id"].as_str().unwrap();
    let resolved = FILE.replace("one", "both");
    let files = [
        ("/a.txt", resolved.as_bytes()),
        ("/dropped.txt", b"changed\n".as_slice()),
    ];
    native
        .revise_files(("private", &owner()), request_id, &files)
        .await;
    let second = FILE.replace("one", "second");
    synced.commit(
        "Second",
        &[("a.txt", &second), ("dropped.txt", "dropped\n")],
    );
    let github = synced.push();
    let (merged, body) = native.merge_request(request_id).await;
    assert_eq!(merged, StatusCode::OK, "{body}");
    assert!(synced.notified_sync().await.is_string());
    assert_eq!(synced.status().await["conflict_request_id"], Value::Null);
    synced.publish().await;
    assert_eq!(synced.main(), github);

    synced.scope_push("/a.txt", &second).await;
    assert_eq!(synced.notified_sync().await, Value::Null);
    synced.publish().await;
    synced.assert_fast_forwarded_from(&github);
    let dropped = github_file(&synced.fake, "main", "dropped.txt");
    assert_eq!(dropped.as_deref(), Some("dropped\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merged_commit_github_drops_before_publication_stays_dropped() {
    let synced = Synced::imported().await;
    let imported = synced.main();
    synced.scope_push("/scope.txt", "scope\n").await;
    synced.commit("Dropped soon", &[("b.txt", "b\n")]);
    synced.push();
    assert_eq!(synced.notified_sync().await, Value::Null);
    synced.git(&["reset", "--hard", &imported]);
    synced.push();
    synced.publish().await;
    assert_eq!(synced.main(), imported);
    assert!(synced.sync().await.is_string());
    synced.publish().await;
    assert_eq!(synced.main(), imported);
}
