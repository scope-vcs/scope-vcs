use super::*;

const AGENTS: &str = "/v1/account/agents";
const CLAUDE: &str = "client_claude";
const CODEX: &str = "https://codex.example/client.json";
const CLAUDE_TOKEN: &str = "Bearer oat_claude";
const REFRESHED_CLAUDE_TOKEN: &str = "Bearer oat_claude_refreshed";
const CODEX_TOKEN: &str = "Bearer oat_codex";
const OUTSIDER_CLAUDE_TOKEN: &str = "Bearer oat_outsider_claude";

fn approve(state: &AppState, bearer: &str, subject: &str, client_id: &str) {
    script_clerk_answer(
        state,
        bearer,
        ClerkOAuthTokenCheck::Active(ClerkOAuthAccessToken {
            client_id: client_id.to_string(),
            subject: subject.to_string(),
            scopes: vec!["read".to_string()],
            audiences: vec![public_mcp_resource().unwrap()],
            expires_at_unix: Some(unix_now() + 3_600),
        }),
    );
}

async fn call(app: &axum::Router, bearer: &str) -> StatusCode {
    rpc(app, Some(bearer), legacy_call("repo_list", json!({})))
        .await
        .status()
}

async fn listed(app: &axum::Router, bearer: &str, count: usize) -> Value {
    loop {
        let agents = app.get(AGENTS, bearer).ok().await["agents"].take();
        let rows = agents.as_array().unwrap();
        if rows.len() == count && rows.iter().all(|agent| !agent["name"].is_null()) {
            return agents;
        }
        tokio::task::yield_now().await;
    }
}

async fn set_access(app: &axum::Router, bearer: &str, client_id: &str, allowed: bool) -> Response {
    app.put(
        AGENTS,
        bearer,
        json!({ "client_id": client_id, "allowed": allowed }),
    )
    .await
}

#[tokio::test]
async fn a_person_cuts_off_one_of_their_agents_until_they_allow_it_again() {
    let (state, app) = signed_in_app().await;
    let owner = bearer_header();
    let outsider = bearer_header_for(OUTSIDER_ID, OUTSIDER_EMAIL);
    scripted_clerk(&state)
        .oauth_application_names
        .lock()
        .unwrap()
        .extend([
            (CLAUDE.into(), " Claude\u{202e}\n Code ".into()),
            (CODEX.into(), "Codex".into()),
        ]);
    approve(&state, CLAUDE_TOKEN, TEST_CLERK_USER_ID, CLAUDE);
    approve(&state, REFRESHED_CLAUDE_TOKEN, TEST_CLERK_USER_ID, CLAUDE);
    approve(&state, CODEX_TOKEN, TEST_CLERK_USER_ID, CODEX);
    approve(&state, OUTSIDER_CLAUDE_TOKEN, OUTSIDER_ID, CLAUDE);
    assert!(listed(&app, &owner, 0).await.as_array().unwrap().is_empty());
    for agent in [CLAUDE_TOKEN, CODEX_TOKEN] {
        assert_eq!(call(&app, agent).await, StatusCode::OK);
    }
    let agents = listed(&app, &owner, 2).await;
    assert!(
        agents
            .as_array()
            .unwrap()
            .iter()
            .any(|agent| agent["name"] == "Claude Code")
    );

    let not_theirs = set_access(&app, &outsider, CLAUDE, false).await;
    assert_eq!(not_theirs.status(), StatusCode::NOT_FOUND);
    assert_eq!(call(&app, OUTSIDER_CLAUDE_TOKEN).await, StatusCode::OK);
    listed(&app, &outsider, 1).await;
    for agent in [CLAUDE_TOKEN, CODEX_TOKEN] {
        assert_eq!(
            app.get(AGENTS, agent).await.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            set_access(&app, agent, CLAUDE, false).await.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(call(&app, agent).await, StatusCode::OK);
    }

    let after = expect_json(
        set_access(&app, &owner, CLAUDE, false).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(after["agents"][1]["client_id"], CLAUDE);
    assert_eq!(after["agents"][1]["revoked"], true);
    assert_eq!(after["agents"][0]["revoked"], false);
    for agent in [CLAUDE_TOKEN, REFRESHED_CLAUDE_TOKEN] {
        assert_eq!(call(&app, agent).await, StatusCode::FORBIDDEN);
        assert_eq!(
            set_access(&app, agent, CLAUDE, true).await.status(),
            StatusCode::UNAUTHORIZED
        );
    }
    state.auth_cache.reset(true);
    assert_eq!(call(&app, CLAUDE_TOKEN).await, StatusCode::FORBIDDEN);
    for agent in [CODEX_TOKEN, OUTSIDER_CLAUDE_TOKEN] {
        assert_eq!(call(&app, agent).await, StatusCode::OK);
    }

    let allowed = set_access(&app, &owner, CLAUDE, true).await;
    assert_eq!(allowed.status(), StatusCode::OK);
    for agent in [CLAUDE_TOKEN, REFRESHED_CLAUDE_TOKEN] {
        assert_eq!(call(&app, agent).await, StatusCode::OK);
    }
}
