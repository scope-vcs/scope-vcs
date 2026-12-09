use super::*;
use crate::workflow_tests::fake_github::reconnect_test_repository;
use scope_domain::{
    repository::RepoRecord,
    requests::{GitHubTestedCommit, RequestCheckEvaluationState},
};
use scope_postgres::db::{NativeAnchorQuery, NativeAnchorScope, NativeAnchorTarget};

fn target(record: &RepoRecord) -> NativeAnchorTarget<'_> {
    NativeAnchorTarget {
        repo_id: &record.id,
        incarnation_id: &record.incarnation_id,
        scope: NativeAnchorScope::GitHub(GITHUB_REPOSITORY_ID),
    }
}

impl Connected {
    async fn sql(&self, sql: &str) {
        let admin = self.state().metadata.admin();
        admin.execute_for_tests(sql).await.unwrap();
    }

    async fn drain(&self) {
        for _ in 0..8 {
            if self.pass().await == 0 {
                return;
            }
        }
    }

    async fn latest_anchor(&self) -> Option<u64> {
        let record = self.record().await;
        let store = self.state().metadata.native_vcs();
        let found = store.git_anchors(target(&record), NativeAnchorQuery::default());
        let latest = found.await.unwrap().chain.into_iter().next();
        latest.map(|commit| commit.repo_seq)
    }

    async fn main_published(&self) -> bool {
        let record = self.record().await;
        let target = target(&record);
        let store = self.state().metadata.native_vcs();
        let main_oid = store
            .main_state(TEST_REPO_ID)
            .await
            .unwrap()
            .unwrap()
            .main_oid;
        let published = store.published_main_oids(target, std::slice::from_ref(&main_oid));
        published.await.unwrap() == [main_oid]
    }

    async fn public_request(&self, name: &str, path: &str, contents: &[u8]) -> (String, String) {
        let native = &self.native;
        let request_id = native.start_request_id(&member(), name, "public").await;
        let files = [(path, contents)];
        let revised = native
            .revise_files(("public", &member()), &request_id, &files)
            .await;
        native.submit(&member(), &request_id).await;
        (request_id, revised.head_oid)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_stale_public_view_evaluations_never_push_full_main_to_public_github() {
    let github = connected(&[REQUIRED_CHECK], false).await;
    let mut public = github_repository(GITHUB_REPOSITORY_ID, GITHUB_FULL_NAME);
    public["private"] = json!(false);
    *github.fake.installation_repositories.lock().unwrap() = vec![(INSTALLATION_ID, public)];
    let (request_id, head_oid) = github
        .public_request("stale", "/docs/stale.md", b"stale\n")
        .await;
    github.approve(&request_id, &head_oid).await;
    github
        .sql(&format!(
            "UPDATE scope_request_check_evaluations
             SET check_private_main_oid = NULL, check_public_base_oid = NULL
             WHERE request_id = '{request_id}'"
        ))
        .await;
    github.drain().await;
    let branch = format!("scope/requests/{request_id}");
    assert_eq!(github.fake.branch_head(&branch), None);
    let held = github.checks(&request_id).await;
    assert_eq!(held["github_push"]["state"], "failed", "{held}");
    assert_eq!(
        held["github_push"]["error"],
        PRIVATE_REQUESTS_WITHHELD_MESSAGE
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_reconnecting_github_forgets_published_anchors() {
    let github = connected(&[], true).await;
    github
        .push_file(("public", &member()), "/docs/a.md", b"a\n")
        .await;
    assert_eq!(github.pass().await, 1);
    assert!(github.latest_anchor().await.is_some());
    std::fs::remove_dir_all(github.fake.repository_path()).unwrap();
    github.fake.create_repository(GITHUB_FULL_NAME);
    reconnect_test_repository(github.state(), GITHUB_REPOSITORY_ID, GITHUB_FULL_NAME, 0).await;
    assert_eq!(github.latest_anchor().await, None);
    github.enable_main_publication().await;
    assert_eq!(github.pass().await, 1);
    let main = github.fake.branch_head("main").unwrap();
    assert_eq!(github.file(&main, "docs/a.md"), Some("a\n".to_string()));
    let connection = github_json(github.state(), "GET", "").await["connection"].clone();
    assert_eq!(
        connection["main_publication"]["latest"]["state"],
        "succeeded"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_main_states_survive_missing_history_through_publication_and_rebuilds() {
    let github = connected(&[], false).await;
    github.sql("DELETE FROM scope_vcs_main_states").await;
    github.enable_main_publication().await;
    assert_eq!(github.pass().await, 1);
    assert!(github.main_published().await);
    github.sql("DELETE FROM scope_vcs_main_states").await;
    github.native.set_rules(&[("/README.md", "private")]).await;
    github.native.frontier().await;
    assert_eq!(github.pass().await, 1);
    assert!(github.main_published().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_export_since_an_anchor_refuses_more_changes_than_its_window() {
    let github = connected(&[], true).await;
    let anchor = github.latest_anchor().await.unwrap();
    for round in 0..3 {
        let path = format!("/docs/{round}.md");
        github
            .push_file(("public", &member()), &path, b"round\n")
            .await;
    }
    let store = github.state().metadata.native_vcs();
    let zones = [zone("private"), zone("public")];
    let bounded = store.export_snapshot_since(TEST_REPO_ID, &zones, (anchor, 2));
    assert_eq!(bounded.await.unwrap(), None);
    let window = store.export_snapshot_since(TEST_REPO_ID, &zones, (anchor, 3));
    assert_eq!(window.await.unwrap().unwrap().changes.len(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_tested_commit_drift_keeps_a_maintainer_approval() {
    let github = connected(&[REQUIRED_CHECK], false).await;
    for path in ["/docs/a.md", "/docs/b.md"] {
        github
            .push_file(("public", &member()), path, b"history\n")
            .await;
    }
    let (request_id, head_oid) = github
        .public_request("drift", "/docs/drift.md", b"drift\n")
        .await;
    github.approve(&request_id, &head_oid).await;
    let approved = github.evaluation(&request_id).await;
    assert_eq!(approved.state, RequestCheckEvaluationState::Started);
    assert!(github.native.prune_public().await.floor_seq > 0);
    github.drain().await;
    let renewed = github.evaluation(&request_id).await;
    assert_eq!(renewed.state, RequestCheckEvaluationState::Started);
    assert_eq!(renewed.check_commit_base, approved.check_commit_base);
    assert_ne!(renewed.tested_oid, approved.tested_oid);
    let branch = format!("scope/requests/{request_id}");
    assert_eq!(github.fake.branch_head(&branch), Some(renewed.tested_oid));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_stacked_public_requests_test_cleanly_after_their_parent_merges() {
    let mut native = native().await;
    native.seed_main().await;
    let parent = native.start_request_id(&member(), "parent", "public").await;
    let files: [(&str, &[u8]); 1] = [("/README.md", b"one\nTWO\nthree\n")];
    let parent_rev = native
        .revise_files(("public", &member()), &parent, &files)
        .await;
    native.submit(&member(), &parent).await;
    let base = json!({
        "kind": "request",
        "request_id": parent,
        "revision_id": parent_rev.revision_id,
        "head_oid": parent_rev.head_oid,
    });
    let body = json!({ "name": "child", "view": "public", "base": base });
    let child = native.start_with(&member(), body).await;
    let files: [(&str, &[u8]); 1] = [("/docs/child.md", b"child\n")];
    let child_rev = native
        .revise_files(("public", &member()), &child, &files)
        .await;
    native.submit(&member(), &child).await;
    let (status, merged) = native.merge_request(&parent).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    let edited = b"one\n2\nthree\n";
    let ops = [upsert("/README.md", edited)];
    native
        .push("private", &owner(), &ops, vec![upload(edited)])
        .await;
    let _fake = connect_github(&mut native.state, &[REQUIRED_CHECK]).await;
    let state = &native.state;
    let request = state
        .metadata
        .requests()
        .request_by_id(&child)
        .await
        .unwrap()
        .unwrap();
    assert!(request.change().unwrap().base.parent_request_id().is_none());
    let repositories = state.metadata.repositories();
    let record = repositories
        .repository_record(TEST_REPO_ID)
        .await
        .unwrap()
        .unwrap();
    let views = repositories
        .current_repository_views(TEST_REPO_ID)
        .await
        .unwrap();
    let tested = (&request, child_rev.revision_id.as_str());
    let tested = github_export::tested_commit(state, &record, &views, tested)
        .await
        .unwrap();
    assert!(
        matches!(tested, GitHubTestedCommit::CheckCommit { .. }),
        "{tested:?}"
    );
}
