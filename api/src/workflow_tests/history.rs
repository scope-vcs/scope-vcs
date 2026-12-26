use super::native_vcs::requests::paths;
use super::*;
use crate::vcs::seed::{SeedCommit, SeedFiles, commit_main, seed_change_id};
use serde_json::{Value, json};

const HISTORY: &str = "/v1/repos/owner/repo/history";

fn change_id(message: &str) -> String {
    seed_change_id(message).to_hex()
}

fn source_ids(page: &Value) -> Vec<String> {
    page["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["source_id"].as_str().unwrap().to_string())
        .collect()
}

async fn commit_as(
    state: &AppState,
    author: &str,
    (message, occurred_at_unix): (&str, i64),
    files: &SeedFiles<'_>,
) {
    let mut repo = find_repo(state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap();
    repo.record.owner_user_id = author.to_string();
    let commit = SeedCommit {
        id: message,
        message,
        occurred_at_unix,
    };
    commit_main(state, &repo, commit, files).await.unwrap();
}

async fn publish_only(state: &AppState, paths: &[&str]) {
    let rules = paths
        .iter()
        .map(|path| (*path, "public"))
        .collect::<Vec<_>>();
    set_test_file_zones(state, &rules).await;
}

async fn private_except(state: &AppState, paths: &[&str]) {
    set_test_default_zone(state, "private").await;
    publish_only(state, paths).await;
}

async fn reclassify(state: &AppState, paths: &[&str]) {
    publish_only(state, paths).await;
    read(state, HISTORY, true).await;
}

async fn status(state: &AppState, uri: &str, owner: bool) -> StatusCode {
    let bearer = owner.then(bearer_header);
    state.get(uri, bearer.as_deref()).status().await
}

async fn read(state: &AppState, uri: &str, owner: bool) -> Value {
    let bearer = owner.then(bearer_header);
    state.get(uri, bearer.as_deref()).ok().await
}

async fn assert_files(state: &AppState, owner: bool, step: &str, expected: &[&str]) {
    let viewer = if owner { "owner" } else { "public" };
    let files = read(state, "/v1/repos/owner/repo/files", owner).await;
    let actual = paths(&files);
    assert_eq!(
        actual.len(),
        expected.len(),
        "{viewer} file count at {step}"
    );
    assert_eq!(actual, expected, "{viewer} file paths at {step}");
}

#[tokio::test]
async fn public_files_and_history_follow_visibility_across_commits_and_revocation() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    private_except(&state, &["/README.md", "/guide.md"]).await;
    let first = ("push 1", 1_700_000_000);
    commit_as(
        &state,
        &test_owner_id(),
        first,
        &[("/README.md", "version 1")],
    )
    .await;
    let all = format!("{HISTORY}?feed=all");
    assert_files(&state, false, "baseline", &["/README.md"]).await;
    let before = read(&state, &all, false).await;
    assert_eq!(before["view"], "public");
    assert_eq!(before["entries"][0]["occurred_at_unix"], 1_700_000_000_i64);
    assert_eq!(before["head_oid"], change_id("push 1"));
    assert_eq!(before["head_oid"], before["entries"][0]["id"]);
    assert_ne!(
        before["head_oid"],
        scope_vcs::blob_id(b"version 1").to_hex()
    );

    let private_author_id = "scope_usr_private_author";
    insert_test_user(
        &state,
        test_user(
            private_author_id,
            "private-author",
            "private-author@example.com",
        ),
    )
    .await;
    let secret = ("Secret change", 1_800_000_000);
    commit_as(
        &state,
        private_author_id,
        secret,
        &[("/secret.txt", "secret")],
    )
    .await;

    assert_files(
        &state,
        true,
        "private addition",
        &["/README.md", "/secret.txt"],
    )
    .await;
    assert_files(&state, false, "private addition", &["/README.md"]).await;
    let public = read(&state, &all, false).await;
    assert_eq!(public, before, "public history after private addition");
    let owner = read(&state, &all, true).await;
    assert_eq!(owner["view"], "private");
    assert_eq!(owner["entries"][0]["message"], "Secret change");
    assert_eq!(owner["entries"][0]["author"], "private-author");
    assert_eq!(owner["entries"][0]["occurred_at_unix"], 1_800_000_000_i64);
    assert_eq!(owner["head_oid"], change_id("Secret change"));
    assert_ne!(owner["head_oid"], before["head_oid"]);

    let mixed = "Publish guide and revise secret";
    commit_as(
        &state,
        &test_owner_id(),
        (mixed, 1_900_000_000),
        &[("/guide.md", "guide"), ("/secret.txt", "revised")],
    )
    .await;
    assert_files(&state, false, "mixed commit", &["/README.md", "/guide.md"]).await;
    let public = read(&state, &all, false).await;
    assert_eq!(
        source_ids(&public),
        [change_id(mixed), change_id("push 1")],
        "public history after mixed commit"
    );
    let entry = &public["entries"][0];
    assert_eq!(
        entry["file_change_count"], 1,
        "public mixed commit: changed files"
    );
    assert!(
        !entry["message"].as_str().unwrap().contains("secret"),
        "public mixed commit exposed private message"
    );

    publish_only(&state, &["/README.md"]).await;
    assert_files(&state, false, "guide revoked", &["/README.md"]).await;
    let public = read(&state, &all, false).await;
    assert_eq!(public, before, "public history after guide revocation");
    let detail = format!("{HISTORY}/{}", change_id(mixed));
    assert_eq!(
        status(&state, &detail, false).await,
        StatusCode::NOT_FOUND,
        "public history detail after guide revocation"
    );
    assert_files(
        &state,
        true,
        "guide revoked",
        &["/README.md", "/guide.md", "/secret.txt"],
    )
    .await;
}

fn changed_files(detail: &Value) -> Vec<(&str, &str, &str)> {
    detail["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| {
            let text = |key: &str| file[key].as_str().unwrap();
            (text("path"), text("kind"), text("label"))
        })
        .collect()
}

#[tokio::test]
async fn public_commit_diff_does_not_leak_private_old_content() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    private_except(&state, &[]).await;
    seed_main(&state, "private draft", &[("/notes.md", "private draft")]).await;
    seed_main(&state, "public release", &[("/notes.md", "public release")]).await;
    let (draft, release) = (change_id("private draft"), change_id("public release"));
    let content = |update: &str, view: &str| {
        format!("/v1/repos/owner/repo/files/content?update={update}&view={view}&path=notes.md")
    };

    let private_list = read(&state, &format!("{HISTORY}?view=private"), true).await;
    assert_eq!(source_ids(&private_list), [release.clone(), draft.clone()]);
    let owner_draft = read(&state, &content(&draft, "private"), true).await;
    assert_text_content(&owner_draft["content"], "private draft");
    let diff = format!("{HISTORY}/{release}/file-diff?view=private&path=/notes.md");
    let private = read(&state, &diff, true).await;
    assert_eq!(private["kind"], "Modified");
    assert_text_content(&private["old_content"], "private draft");
    assert_text_content(&private["new_content"], "public release");

    reclassify(&state, &["/notes.md"]).await;
    let public_list = read(&state, &format!("{HISTORY}?view=public&feed=all"), false).await;
    let public_id = public_list["entries"][0]["source_id"].as_str().unwrap();
    assert_eq!(source_ids(&public_list), [public_id]);
    let detail = read(&state, &format!("{HISTORY}/{public_id}?view=public"), false).await;
    assert_eq!(changed_files(&detail), [("/notes.md", "Added", "public")]);
    let diff = format!("{HISTORY}/{public_id}/file-diff?view=public&path=/notes.md");
    let public = read(&state, &diff, false).await;
    assert_eq!(public["kind"], "Added");
    assert_eq!(public["old_content"], Value::Null);
    assert_text_content(&public["new_content"], "public release");
    let at_update = read(&state, &content(public_id, "public"), false).await;
    assert_text_content(&at_update["content"], "public release");
    let moved = read(&state, &content(public_id, "private"), true).await;
    assert_text_content(&moved["content"], "public release");
    assert_eq!(moved["label"], "public");

    for hidden in [&draft, &release] {
        let uri = content(hidden, "public");
        assert_eq!(status(&state, &uri, false).await, StatusCode::NOT_FOUND);
        let uri = format!("{HISTORY}/{hidden}?view=public");
        assert_eq!(status(&state, &uri, false).await, StatusCode::NOT_FOUND);
        let uri = format!("{HISTORY}/{hidden}/file-diff?view=public&path=/notes.md");
        assert_eq!(status(&state, &uri, false).await, StatusCode::NOT_FOUND);
    }
    let searched = read(
        &state,
        &format!("{HISTORY}?view=public&search=draft"),
        false,
    )
    .await;
    assert!(source_ids(&searched).is_empty());
}

#[tokio::test]
async fn public_history_hides_control_files_their_number_and_their_credit() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    private_except(&state, &["/README.md", "/docs/**"]).await;
    let pushes: [(&str, &SeedFiles<'_>); 4] = [
        ("Plain", &[("/README.md", "1")]),
        (
            "Control beside",
            &[("/README.md", "2"), ("/docs/a.md", "a")],
        ),
        ("Only control", &[("/docs/b.md", "b")]),
        ("Rules", &[("/README.md", "3"), ("/docs/c.md", "c")]),
    ];
    for (at, (message, files)) in (1_700_000_000..).zip(pushes) {
        commit_as(&state, &test_owner_id(), (message, at), files).await;
    }
    for (from, to) in [
        ("/docs/a.md", "/.scope/config.json"),
        ("/docs/b.md", "/.scope"),
        ("/docs/c.md", "/.scope/RULES.md"),
    ] {
        state
            .metadata
            .admin()
            .execute_for_tests(&format!(
                "UPDATE scope_vcs_delta_log
                 SET ops_json = replace(ops_json::TEXT, '\"{from}\"', '\"{to}\"')::JSONB"
            ))
            .await
            .unwrap();
    }

    let summary = |page: &Value| {
        let entries = page["entries"].as_array().unwrap().iter();
        entries
            .map(|entry| {
                json!([
                    entry["message"],
                    entry["file_change_count"],
                    entry["author"].is_null(),
                    entry["occurred_at_unix"],
                ])
            })
            .collect::<Vec<_>>()
    };
    let public = read(&state, HISTORY, false).await;
    assert_eq!(
        summary(&public),
        [
            json!(["Rules", 2, false, 1_700_000_003]),
            json!(["Projected public update", 1, true, null]),
            json!(["Plain", 1, false, 1_700_000_000]),
        ]
    );
    for entry in public["entries"].as_array().unwrap() {
        let id = entry["id"].as_str().unwrap();
        let detail = read(&state, &format!("{HISTORY}/{id}"), false).await;
        assert_eq!(entry["file_change_count"], changed_files(&detail).len());
        for shared in ["message", "author", "occurred_at_unix"] {
            assert_eq!(entry[shared], detail[shared], "{shared}");
        }
    }
    let searched = read(&state, &format!("{HISTORY}?search=control"), false).await;
    assert!(source_ids(&searched).is_empty());
    let owner = read(&state, HISTORY, true).await;
    assert_eq!(owner["entries"].as_array().unwrap().len(), 4);
    assert_eq!(owner["entries"][2]["file_change_count"], 2);
}
