use super::*;
use crate::{
    git::command::git_stdout_text,
    workflow_tests::{
        fake_github::{GITHUB_REPOSITORY_ID, github_api},
        git_request_refs::github_checks::push_pass,
    },
};
use scope_postgres::db::{NativeAnchorQuery, NativeAnchorScope, NativeAnchorTarget};
use serde_json::json;
use std::path::Path;

async fn git(dir: &Path, bearer: Option<&str>, args: &[&str]) -> String {
    let mut command = std::process::Command::new("git");
    command
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", "credential.helper="]);
    if let Some(bearer) = bearer {
        command
            .arg("-c")
            .arg(format!("http.extraHeader=Authorization: {bearer}"));
    }
    command.args(args);
    let output = tokio::task::spawn_blocking(move || command.output().unwrap())
        .await
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "git {args:?}: {stderr}");
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

async fn latest_anchor(native: &Native, scope: NativeAnchorScope<'_>) -> Option<String> {
    let repositories = native.state.metadata.repositories();
    let record = repositories.repository_record(TEST_REPO_ID).await.unwrap();
    let record = record.unwrap();
    let target = NativeAnchorTarget {
        repo_id: &record.id,
        incarnation_id: &record.incarnation_id,
        scope,
    };
    let store = native.state.metadata.native_vcs();
    let found = store.git_anchors(target, NativeAnchorQuery::default());
    found
        .await
        .unwrap()
        .chain
        .into_iter()
        .next()
        .map(|anchor| anchor.git_oid)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backfill_native_anchors_git_history_so_clones_and_github_fast_forward() {
    let pushed = pushed("native-backfill-anchors", true).await;
    let (native, fake) = (&pushed.native, pushed.fake.clone().unwrap());
    let body = Some(json!({ "enabled": true }));
    let enabled = github_api(&native.state, "PUT", "/main-publication", &owner(), body).await;
    assert_eq!(enabled.status(), StatusCode::OK);
    push_pass(&native.state, unix_now()).await;
    let repo = find_repo(&native.state, TEST_REPO_OWNER, TEST_REPO_NAME).await;
    let head = repo.unwrap().git_head.unwrap().head_oid;
    assert_eq!(fake.branch_head("main").as_deref(), Some(head.as_str()));

    let root = tempfile::tempdir().unwrap();
    let url = |view: &str| format!("{}/git/{view}/{TEST_REPO_ID}", pushed.origin);
    let clone = ["clone", "--quiet", &url("private"), "full"];
    git(root.path(), Some(&owner()), &clone).await;
    let clone = ["clone", "--quiet", &url("public"), "public"];
    git(root.path(), None, &clone).await;
    let (full, public) = (root.path().join("full"), root.path().join("public"));
    assert_eq!(git(&full, None, &["rev-parse", "HEAD"]).await, head);
    let public_head = git(&public, None, &["rev-parse", "HEAD"]).await;
    let config = read(native, "/v1/repos/owner/repo/config", Some(&owner())).await;
    assert_eq!(config["head_oid"], head.as_str());

    backfill(&native.state, TEST_REPO_OWNER, TEST_REPO_NAME, false)
        .await
        .unwrap();
    let anchored = [
        (NativeAnchorScope::View("private"), &head),
        (NativeAnchorScope::View("public"), &public_head),
        (NativeAnchorScope::GitHub(GITHUB_REPOSITORY_ID), &head),
    ];
    for (scope, oid) in anchored {
        assert_eq!(latest_anchor(native, scope).await.as_ref(), Some(oid));
    }
    let config = read(native, "/v1/repos/owner/repo/config", Some(&owner())).await;
    assert_eq!(config["head_oid"], Value::Null);
    let repositories = native.state.metadata.repositories();
    let moved = find_repo(&native.state, TEST_REPO_OWNER, TEST_REPO_NAME).await;
    let moved = moved.unwrap();
    assert_eq!(moved.git_head, None);
    let incarnation = moved.incarnation();
    let source = repositories.repository_content_source(&incarnation);
    assert_eq!(source.await.unwrap(), None);
    let owner_id = test_owner_id();
    let pushing = repositories.git_push_state(TEST_REPO_OWNER, TEST_REPO_NAME, &owner_id);
    assert_eq!(pushing.await.unwrap().unwrap().git_head, None);
    let reading = repositories.git_read_source(TEST_REPO_OWNER, TEST_REPO_NAME, None);
    assert_eq!(reading.await.unwrap().unwrap().git_head, None);
    let intent = json!({ "head_oid": head, "view": "private" }).to_string();
    let uri = "/v1/repos/owner/repo/push-intents";
    let (code, bytes) = native.call("POST", uri, Some(&owner()), Some(intent)).await;
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(code, StatusCode::CONFLICT, "{text}");
    assert!(text.contains("native Scope VCS"), "{text}");

    let pull = ["pull", "--quiet", "--ff-only"];
    git(&full, Some(&owner()), &pull).await;
    assert_eq!(git(&full, None, &["rev-parse", "HEAD"]).await, head);
    let after = b"after the backfill\n";
    let ops = [upsert("/docs/after.md", after)];
    native
        .push("private", &owner(), &ops, vec![upload(after)])
        .await;
    git(&full, Some(&owner()), &pull).await;
    git(&public, None, &pull).await;
    assert_eq!(git(&full, None, &["rev-parse", "HEAD~1"]).await, head);
    assert_eq!(
        git(&public, None, &["rev-parse", "HEAD~1"]).await,
        public_head
    );
    for dir in [&full, &public] {
        let written = fs::read_to_string(dir.join("docs/after.md")).unwrap();
        assert_eq!(written.as_bytes(), after);
    }

    push_pass(&native.state, unix_now()).await;
    let published = fake.branch_head("main").unwrap();
    assert_ne!(published, head);
    let parent = format!("{published}^");
    let parent = git_stdout_text(&fake.repository_path(), &["rev-parse", &parent], "read");
    assert_eq!(parent.unwrap().trim(), head);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backfill_native_without_a_git_head_seeds_no_anchors() {
    let native = native().await;
    native.set_backend("git").await;
    let moved = backfill(&native.state, TEST_REPO_OWNER, TEST_REPO_NAME, false)
        .await
        .unwrap();
    assert_eq!(moved.change_id, None);
    assert_eq!(backend(&native).await, "native");
    for view in ["private", "public"] {
        let scope = NativeAnchorScope::View(view);
        assert_eq!(latest_anchor(&native, scope).await, None);
    }
}
