use super::*;
use crate::vcs::seed::{SeedCommit, SeedFiles, commit_main, seed_change_id};
use scope_domain::views::ZoneId;
use serde_json::Value;

mod authors;
mod feeds;
mod pagination;

const HISTORY: &str = "/v1/repos/owner/repo/history";
const REBUILD_MESSAGE: &str = "Rebuild zones after a visibility policy change";
const PROJECTED: &str = "Projected public update";

fn change_id(message: &str) -> String {
    seed_change_id(message).to_hex()
}

fn push_ids(indexes: impl Iterator<Item = usize>) -> Vec<String> {
    indexes
        .map(|index| change_id(&format!("push {index}")))
        .collect()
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

async fn seed_pushes(state: &AppState, indexes: std::ops::RangeInclusive<usize>) {
    for index in indexes {
        let content = format!("version {index}");
        seed_main(state, &format!("push {index}"), &[("/README.md", &content)]).await;
    }
}

async fn status(state: &AppState, uri: &str, owner: bool) -> StatusCode {
    let bearer = owner.then(bearer_header);
    api_request(router(state.clone()), "GET", uri, bearer.as_deref(), None)
        .await
        .status()
}

async fn read(state: &AppState, uri: &str, owner: bool) -> Value {
    let bearer = owner.then(bearer_header);
    let response = api_request(router(state.clone()), "GET", uri, bearer.as_deref(), None).await;
    expect_json(response, StatusCode::OK).await
}

#[tokio::test]
async fn latest_history_metadata_and_revision_ignore_private_only_activity() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    private_except(&state, &["/README.md"]).await;
    let first = ("push 1", 1_700_000_000);
    commit_as(
        &state,
        &test_owner_id(),
        first,
        &[("/README.md", "version 1")],
    )
    .await;
    let all = format!("{HISTORY}?feed=all");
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
    state
        .metadata
        .auth()
        .insert_user_for_tests(test_user(
            private_author_id,
            "private-author",
            "private-author@example.com",
        ))
        .await
        .unwrap();
    let secret = ("Secret change", 1_800_000_000);
    commit_as(
        &state,
        private_author_id,
        secret,
        &[("/secret.txt", "secret")],
    )
    .await;

    let public = read(&state, &all, false).await;
    assert_eq!(public, before);
    let owner = read(&state, &all, true).await;
    assert_eq!(owner["view"], "private");
    assert_eq!(owner["entries"][0]["message"], "Secret change");
    assert_eq!(owner["entries"][0]["author"], "private-author");
    assert_eq!(owner["entries"][0]["occurred_at_unix"], 1_800_000_000_i64);
    assert_eq!(owner["head_oid"], change_id("Secret change"));
    assert_ne!(owner["head_oid"], before["head_oid"]);
}

#[tokio::test]
async fn history_defaults_to_the_readers_broadest_view() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    private_except(&state, &["/README.md"]).await;
    seed_pushes(&state, 1..=1).await;

    let public = read(&state, HISTORY, false).await;
    assert_eq!(public["view"], "public");
    assert_eq!(public["feed"], "updates");
    assert_eq!(source_ids(&public), push_ids(1..=1));

    let maintainer = read(&state, HISTORY, true).await;
    assert_eq!(maintainer["view"], "private");
    assert_eq!(source_ids(&maintainer), push_ids(1..=1));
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
async fn mixed_visibility_set_is_one_update_with_exact_transitions() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    private_except(&state, &["/one.md"]).await;
    seed_main(&state, "initial", &[("/one.md", "one"), ("/two.md", "two")]).await;
    reclassify(&state, &["/two.md"]).await;

    let private = read(&state, &format!("{HISTORY}?feed=all&view=private"), true).await;
    let update = &private["entries"][0];
    let id = update["source_id"].as_str().unwrap();
    assert_eq!(update["kind"], "visibility_change");
    assert_eq!(update["message"], REBUILD_MESSAGE);
    assert!(update["author"].is_null());
    assert!(update["occurred_at_unix"].is_number());
    assert_eq!(update["file_change_count"], 2);
    let visibility = read(
        &state,
        &format!("{HISTORY}?feed=visibility&view=private"),
        true,
    )
    .await;
    assert_eq!(source_ids(&visibility), [id]);

    let detail = read(&state, &format!("{HISTORY}/{id}?view=private"), true).await;
    assert!(detail["author"].is_null());
    assert_eq!(
        changed_files(&detail),
        [
            ("/one.md", "Added", "private"),
            ("/two.md", "Added", "public")
        ]
    );

    let public = read(&state, &format!("{HISTORY}?feed=all&view=public"), false).await;
    assert_eq!(source_ids(&public), [id]);
    assert_eq!(public["entries"][0]["kind"], "visibility_change");
    assert!(public["entries"][0]["author"].is_null());
    assert!(public["entries"][0]["occurred_at_unix"].is_null());
    assert_eq!(public["entries"][0]["file_change_count"], 1);
    let detail = read(&state, &format!("{HISTORY}/{id}?view=public"), false).await;
    assert_eq!(changed_files(&detail), [("/two.md", "Added", "public")]);
    assert!(!detail.to_string().contains("one.md"), "{detail}");
    let hidden = format!("{HISTORY}/{id}/file-diff?view=public&path=/one.md");
    assert_eq!(status(&state, &hidden, false).await, StatusCode::NOT_FOUND);
    let shown = format!("{HISTORY}/{id}/file-diff?view=public&path=/two.md");
    let shown = read(&state, &shown, false).await;
    assert!(shown["old_content"].is_null());
    assert_text_content(&shown["new_content"], "two");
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
