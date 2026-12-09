use super::fake_github::{
    GITHUB_REPOSITORY_ID, GOOD_CODE, INSTALLATION_ID, InstallationState, WEBHOOK_SECRET,
    github_api, github_json, github_repository, github_state, user_repository, webhook,
};
use super::*;
use std::sync::atomic::Ordering;

async fn setup_state(state: &AppState, bearer: &str) -> String {
    authorize(state, bearer, serde_json::json!({})).await["state"].clone()
}

async fn authorize(
    state: &AppState,
    bearer: &str,
    body: serde_json::Value,
) -> BTreeMap<String, String> {
    let body = expect_json(
        authorize_response(state, bearer, body).await,
        StatusCode::OK,
    )
    .await;
    let url = url::Url::parse(body["authorize_url"].as_str().unwrap()).unwrap();
    assert_eq!(url.path(), "/login/oauth/authorize");
    let query = url.query_pairs().into_owned().collect::<BTreeMap<_, _>>();
    assert_eq!(query["client_id"], "Iv1.client");
    query
}

async fn authorize_response(state: &AppState, bearer: &str, body: serde_json::Value) -> Response {
    github_api(state, "POST", "/authorize", bearer, Some(body)).await
}

async fn setup(state: &AppState, bearer: &str, setup_state: &str, code: &str) -> Response {
    api_request(
        router(state.clone()),
        "POST",
        "/v1/github/setup",
        Some(bearer),
        Some(&serde_json::json!({ "state": setup_state, "code": code }).to_string()),
    )
    .await
}

async fn grant(state: &AppState) -> String {
    let setup_state = setup_state(state, &bearer_header()).await;
    let body = expect_json(
        setup(state, &bearer_header(), &setup_state, GOOD_CODE).await,
        StatusCode::OK,
    )
    .await;
    body["grant"].as_str().unwrap().to_string()
}

async fn connect(state: &AppState, bearer: &str, grant: &str, repository_id: u64) -> Response {
    github_api(
        state,
        "POST",
        "",
        bearer,
        Some(serde_json::json!({
            "grant": grant,
            "github_repository_id": repository_id,
            "run_import_count": 50,
        })),
    )
    .await
}

async fn connection(state: &AppState) -> serde_json::Value {
    github_json(state, "GET", "").await
}

async fn add_member(state: &AppState) -> String {
    let subject = "user_github_member";
    let email = "github-member@example.com";
    let id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", subject);
    state
        .metadata
        .auth()
        .insert_user_for_tests(test_user(&id, "github-member", email))
        .await
        .unwrap();
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, |repo| {
            repo.collaboration.members.push(test_repository_member(
                TEST_REPO_ID,
                id,
                RepositoryMemberPermissions::read_only(
                    scope_domain::views::ViewId::parse("private").unwrap(),
                ),
            ));
        })
        .await
        .unwrap();
    bearer_header_for(subject, email)
}

#[tokio::test]
async fn a_maintainer_connects_through_github_setup() {
    let (state, fake) = github_state().await;
    assert_eq!(
        connection(&state).await,
        serde_json::json!({ "configured": true, "connection": null, "required_checks": [], "review_bots": [], "unlisted_review_bots": [], "can_confirm_public": true, "can_publish_main": true, "run_import_count": 50, "run_import": null, "issue_import_default_view": null, "issue_import": null })
    );
    let mut events = state.repo_events.subscribe(TEST_REPO_ID);

    let member = add_member(&state).await;
    let setup_state = setup_state(&state, &member).await;
    let body = expect_json(
        setup(&state, &member, &setup_state, GOOD_CODE).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(body["owner_handle"], "owner");
    assert_eq!(body["repo_name"], "repo");
    assert_eq!(body["run_import_count"], 50);
    assert!(
        body["install_url"]
            .as_str()
            .unwrap()
            .ends_with("/apps/scope-checks/installations/new")
    );
    assert_eq!(
        body["repositories"],
        serde_json::json!([{ "id": GITHUB_REPOSITORY_ID, "full_name": "octo/checks", "private": true }])
    );
    let grant = body["grant"].as_str().unwrap();

    let connected = expect_json(
        connect(&state, &member, grant, GITHUB_REPOSITORY_ID).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(connected["configured"], true);
    assert_eq!(connected["connection"]["github_full_name"], "octo/checks");
    assert_eq!(
        connected["connection"]["github_url"],
        "https://github.com/octo/checks"
    );
    assert_eq!(
        connected["connection"]["connected_by"]["handle"],
        "github-member"
    );
    assert_eq!(
        connected["connection"]["disconnected"],
        serde_json::Value::Null
    );
    assert_eq!(connected["connection"]["public_on_github"], false);
    assert_eq!(connected["connection"]["public_confirmed"], true);
    assert_eq!(connected["run_import"]["state"], "queued");
    assert_eq!(connected["run_import"]["run_count"], 50);
    let owner_view = connection(&state).await;
    assert_eq!(owner_view["connection"], connected["connection"]);
    assert_eq!(connected["can_confirm_public"], false);
    assert_eq!(owner_view["can_confirm_public"], true);
    assert_eq!(connected["can_publish_main"], false);
    assert_eq!(owner_view["can_publish_main"], true);
    assert_eq!(
        owner_view["connection"]["main_publication"],
        serde_json::json!({ "enabled": false, "latest": null })
    );
    assert_eq!(
        events.try_recv().unwrap().event.kind,
        crate::repo_events::RepoChangeKind::RepositoryChanged {
            reason: "github-connection-changed".into()
        }
    );

    expect_json(
        connect(&state, &member, grant, GITHUB_REPOSITORY_ID).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(fake.token_mints.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_public_github_repository_connects_only_with_a_confirmation_from_who_may_publish() {
    let (state, fake) = github_state().await;
    let mut public = github_repository(45, "octo/public");
    public["private"] = serde_json::json!(false);
    let mut user_public = user_repository(45, "octo/public", true);
    user_public["private"] = serde_json::json!(false);
    fake.user_repositories
        .lock()
        .unwrap()
        .push((INSTALLATION_ID, user_public));
    fake.installation_repositories
        .lock()
        .unwrap()
        .push((INSTALLATION_ID, public));
    let connect_public = |bearer: String, grant: String, acknowledge_public: bool| {
        let state = state.clone();
        async move {
            github_api(
                &state,
                "POST",
                "",
                &bearer,
                Some(serde_json::json!({
                    "grant": grant,
                    "github_repository_id": 45,
                    "acknowledge_public": acknowledge_public,
                    "run_import_count": 0,
                })),
            )
            .await
        }
    };

    let member = add_member(&state).await;
    let setup_state = setup_state(&state, &member).await;
    let member_grant = expect_json(
        setup(&state, &member, &setup_state, GOOD_CODE).await,
        StatusCode::OK,
    )
    .await["grant"]
        .as_str()
        .unwrap()
        .to_string();
    let refused = connect_public(member, member_grant, true).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);

    let grant = grant(&state).await;
    let unconfirmed = connect_public(bearer_header(), grant.clone(), false).await;
    assert_eq!(
        expect_json(unconfirmed, StatusCode::CONFLICT).await["message"],
        scope_domain::github::connection::PUBLIC_GITHUB_REPOSITORY_CONFIRMATION
    );
    assert_eq!(
        connection(&state).await["connection"],
        serde_json::Value::Null
    );
    let connected = expect_json(
        connect_public(bearer_header(), grant, true).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(connected["connection"]["public_on_github"], true);
    assert_eq!(connected["connection"]["public_confirmed"], true);
    assert_eq!(connected["can_confirm_public"], true);
}

#[tokio::test]
async fn a_maintainer_disconnects() {
    let (state, _fake) = github_state().await;
    let grant = grant(&state).await;
    expect_json(
        connect(&state, &bearer_header(), &grant, GITHUB_REPOSITORY_ID).await,
        StatusCode::OK,
    )
    .await;
    let body = github_json(&state, "DELETE", "").await;
    assert_eq!(
        body,
        serde_json::json!({ "configured": true, "connection": null, "required_checks": [], "review_bots": [], "unlisted_review_bots": [], "can_confirm_public": true, "can_publish_main": true, "run_import_count": 50, "run_import": null, "issue_import_default_view": null, "issue_import": null })
    );
    let again = github_api(&state, "DELETE", "", &bearer_header(), None).await;
    assert_eq!(again.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn webhooks_disconnect_links_github_confirms_are_gone() {
    let (state, fake) = github_state().await;
    let grant = grant(&state).await;
    let installation = serde_json::json!({ "id": INSTALLATION_ID });

    expect_json(
        connect(&state, &bearer_header(), &grant, GITHUB_REPOSITORY_ID).await,
        StatusCode::OK,
    )
    .await;
    let forged = webhook(
        &state,
        "installation",
        serde_json::json!({ "action": "deleted", "installation": installation }),
        "wrong-secret",
    )
    .await;
    assert_eq!(forged.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        connection(&state).await["connection"]["disconnected"],
        serde_json::Value::Null
    );

    let ignored = webhook(
        &state,
        "check_run",
        serde_json::json!({ "action": "completed" }),
        WEBHOOK_SECRET,
    )
    .await;
    assert_eq!(ignored.status(), StatusCode::NO_CONTENT);

    for (event, body, reason, take_away) in [
        (
            "installation",
            serde_json::json!({ "action": "deleted", "installation": installation }),
            "app_uninstalled",
            Some(InstallationState::Uninstalled),
        ),
        (
            "installation",
            serde_json::json!({ "action": "suspend", "installation": installation }),
            "installation_suspended",
            Some(InstallationState::Suspended),
        ),
        (
            "installation_repositories",
            serde_json::json!({
                "action": "removed",
                "installation": installation,
                "repositories_removed": [{ "id": GITHUB_REPOSITORY_ID, "full_name": "octo/checks" }],
            }),
            "repository_removed",
            None,
        ),
    ] {
        fake.installation_states.lock().unwrap().clear();
        *fake.installation_repositories.lock().unwrap() = vec![(
            INSTALLATION_ID,
            github_repository(GITHUB_REPOSITORY_ID, "octo/checks"),
        )];
        expect_json(
            connect(&state, &bearer_header(), &grant, GITHUB_REPOSITORY_ID).await,
            StatusCode::OK,
        )
        .await;
        match take_away {
            Some(installation_state) => {
                fake.installation_states
                    .lock()
                    .unwrap()
                    .insert(INSTALLATION_ID, installation_state);
            }
            None => fake.installation_repositories.lock().unwrap().clear(),
        }
        let mut events = state.repo_events.subscribe(TEST_REPO_ID);
        let delivery = webhook(&state, event, body, WEBHOOK_SECRET).await;
        assert_eq!(delivery.status(), StatusCode::NO_CONTENT);
        let disconnected = connection(&state).await["connection"]["disconnected"].clone();
        assert_eq!(disconnected["reason"], reason, "{event}");
        assert_eq!(
            events.try_recv().unwrap().event.kind,
            crate::repo_events::RepoChangeKind::RepositoryChanged {
                reason: "github-connection-changed".into()
            }
        );
    }
}
