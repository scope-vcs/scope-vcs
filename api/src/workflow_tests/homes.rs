use super::*;
use serde_json::json;

#[tokio::test]
async fn repository_homes_isolate_personal_overrides_and_reject_stale_edits() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let app = router(state.clone());
    let owner = bearer_header();
    let reader = bearer_header_for("user_reader", "reader@example.com");
    let personal = "/v1/repos/owner/repo/home/personal";
    let repository = "/v1/repos/owner/repo/home/repository";
    let effective = "/v1/repos/owner/repo/home/effective";
    let shared = json!({"expected_version": 0, "html": "<h1>Project</h1>"});
    let mine = json!({"expected_version": 0, "html": "<h1>My desk</h1>"});

    app.put(repository, &owner, &shared).ok().await;
    app.get(effective, &reader)
        .expect_status(StatusCode::NOT_FOUND)
        .await;
    app.put(personal, &reader, &mine)
        .expect_status(StatusCode::NOT_FOUND)
        .await;
    repo_with_readme(&state).await;

    app.get(personal, None)
        .expect_status(StatusCode::UNAUTHORIZED)
        .await;
    app.put(repository, &reader, &mine)
        .expect_status(StatusCode::FORBIDDEN)
        .await;
    app.put(
        personal,
        &reader,
        json!({"expected_version": 0, "html": "<script>alert(1)</script>"}),
    )
    .expect_status(StatusCode::BAD_REQUEST)
    .await;
    let saved = app.put(personal, &reader, &mine).ok().await;
    assert_eq!(app.get(effective, &reader).ok().await["html"], mine["html"]);
    assert_eq!(
        app.get(repository, &reader).ok().await["html"],
        shared["html"]
    );
    assert_eq!(
        app.get(effective, &owner).ok().await["html"],
        shared["html"]
    );
    assert_eq!(app.get(effective, None).ok().await["html"], shared["html"]);

    let clear = json!({"expected_version": saved["version"], "html": null});
    app.put(personal, &reader, &clear).ok().await;
    app.put(personal, &reader, &mine)
        .expect_status(StatusCode::CONFLICT)
        .await;
    assert_eq!(
        app.get(effective, &reader).ok().await["html"],
        shared["html"]
    );

    app.delete("/v1/repos/owner/repo", &owner).ok().await;
    app.post("/v1/repos", &owner, json!({"name": "repo"}))
        .ok()
        .await;
    assert!(app.get(effective, &owner).ok().await["html"].is_null());
}

#[tokio::test]
async fn repository_home_counts_merges_only_for_the_owners_effective_view() {
    use scope_postgres::db::{HomeTarget, scope_user_id_for_auth_identity};

    let native = native_vcs::native().await;
    repo_with_readme(&native.state).await;
    let owner = bearer_header();
    let id = native.start_request_id(&owner, "chart", "private").await;
    native
        .revise_files(("private", &owner), &id, &[("/feature", b"change")])
        .await;
    let store = native.state.metadata.repositories();
    let owner_id = test_owner_id();
    let member_id = scope_user_id_for_auth_identity("clerk", native_vcs::MEMBER_SUBJECT);
    let activity = || store.home(TEST_REPO_ID, Some(&owner_id), HomeTarget::Effective, true);
    let before = activity().await.unwrap().daily_merges.unwrap();
    assert_eq!(before.len(), 35);
    assert_eq!(before.values().sum::<u64>(), 0);
    let (status, body) = native.submit_and_merge(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = activity().await.unwrap().daily_merges.unwrap();
    assert_eq!(after.values().sum::<u64>(), 1);
    for (user, target) in [
        (None, HomeTarget::Effective),
        (Some(member_id.as_str()), HomeTarget::Effective),
        (Some(owner_id.as_str()), HomeTarget::Repository),
        (Some(owner_id.as_str()), HomeTarget::Personal),
    ] {
        let home = store.home(TEST_REPO_ID, user, target, true).await.unwrap();
        assert!(home.daily_merges.is_none());
    }
    let other = native
        .app
        .get("/v1/repos/owner/repo/home/effective", &owner)
        .ok()
        .await;
    assert!(other.get("daily_merges").is_none());
}
