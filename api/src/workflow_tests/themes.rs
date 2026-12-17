use super::*;
use serde_json::json;

#[tokio::test]
async fn themes_isolate_accounts_and_repositories_and_reject_stale_edits() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let owner = bearer_header();
    let member = add_test_member(
        &state,
        ("user_member", "member", "member@example.com"),
        member_permissions(true, false),
    )
    .await;
    let reader = bearer_header_for("user_reader", "reader@example.com");
    let app = router(state.clone());
    let account = "/v1/account/theme";
    let personal = "/v1/repos/owner/repo/theme/personal";
    let repository = "/v1/repos/owner/repo/theme/repository";
    let global = json!({"expected_version": 0, "theme": r#"{ "repositoryThemes": false }"#});
    let shared = json!({"expected_version": 0, "theme": r#"{"name":"Shared"}"#});
    let mine = json!({"expected_version": 0, "theme": r#"{"name":"Mine"}"#});

    app.get(account, None)
        .expect_status(StatusCode::UNAUTHORIZED)
        .await;
    app.put(account, None, &global)
        .expect_status(StatusCode::UNAUTHORIZED)
        .await;
    app.put(account, &reader, &global).ok().await;
    assert!(app.get(account, &owner).ok().await["theme"].is_null());
    app.put(repository, &member, &shared)
        .expect_status(StatusCode::FORBIDDEN)
        .await;
    app.put(repository, &owner, &global)
        .expect_status(StatusCode::BAD_REQUEST)
        .await;
    app.put(repository, &owner, &shared).ok().await;
    app.get(repository, &reader)
        .expect_status(StatusCode::NOT_FOUND)
        .await;
    app.put(personal, &reader, &mine)
        .expect_status(StatusCode::NOT_FOUND)
        .await;

    repo_with_readme(&state).await;
    assert_eq!(
        app.get(repository, None).ok().await["theme"],
        shared["theme"]
    );
    app.get(personal, None)
        .expect_status(StatusCode::UNAUTHORIZED)
        .await;
    let saved = app.put(personal, &reader, &mine).ok().await;
    assert_eq!(
        app.get(personal, &reader).ok().await["theme"],
        mine["theme"]
    );
    assert!(app.get(personal, &owner).ok().await["theme"].is_null());
    app.put(
        personal,
        &reader,
        json!({"expected_version": saved["version"]}),
    )
    .expect_status(StatusCode::UNPROCESSABLE_ENTITY)
    .await;
    let clear = json!({"expected_version": saved["version"], "theme": null});
    app.put(personal, &reader, &clear).ok().await;
    app.put(personal, &reader, &mine)
        .expect_status(StatusCode::CONFLICT)
        .await;
    assert!(app.get(personal, &reader).ok().await["theme"].is_null());
    assert_eq!(
        app.get(repository, None).ok().await["theme"],
        shared["theme"]
    );

    app.delete("/v1/repos/owner/repo", &owner).ok().await;
    assert_eq!(
        app.get(account, &reader).ok().await["theme"],
        global["theme"]
    );
    app.post("/v1/repos", &owner, json!({"name": "repo"}))
        .ok()
        .await;
    assert!(app.get(repository, &owner).ok().await["theme"].is_null());
}
