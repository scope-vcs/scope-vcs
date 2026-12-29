use super::*;
use crate::auth::{agent::verified_agent_token, cache::AGENT_TOKEN_RECHECKS};

async fn rechecks_finish(state: &AppState) {
    while state.auth_cache.agent_token_rechecks.available_permits() < AGENT_TOKEN_RECHECKS {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_revoked_agent_is_refused_after_a_recheck_that_no_call_waits_for() {
    const NARROWED_AGENT: &str = "Bearer oat_narrowed";
    const OUTAGE_AGENT: &str = "Bearer oat_outage";
    let (state, app) = signed_in_app().await;
    let resource = public_mcp_resource().unwrap();
    let list = async |agent: &str| {
        rpc(&app, Some(agent), legacy_call("repo_list", json!({})))
            .await
            .status()
    };
    let agents = [OWNER_AGENT, NARROWED_AGENT, OUTAGE_AGENT];
    for agent in agents {
        grant(&state, agent, TEST_CLERK_USER_ID, &["read"], &resource);
        assert_eq!(list(agent).await, StatusCode::OK);
    }
    script_clerk_answer(&state, OWNER_AGENT, ClerkOAuthTokenCheck::Inactive);
    grant(
        &state,
        NARROWED_AGENT,
        TEST_CLERK_USER_ID,
        &["profile"],
        &resource,
    );
    script_clerk_answer(
        &state,
        OUTAGE_AGENT,
        ClerkOAuthTokenCheck::Unavailable("Clerk answered 503".into()),
    );

    pass_time(Duration::from_secs(15)).await;
    let clerk = scripted_clerk(&state);
    clerk.oauth_checks.lock().unwrap().clear();
    let slow_clerk = clerk.oauth_replies.lock().await;
    for agent in [agents, agents].concat() {
        assert_eq!(list(agent).await, StatusCode::OK, "{agent}");
    }
    let checked = clerk.oauth_checks.lock().unwrap().clone();
    assert_eq!(checked, ["oat_owner", "oat_narrowed", "oat_outage"]);
    drop(slow_clerk);
    rechecks_finish(&state).await;

    assert_eq!(list(OWNER_AGENT).await, StatusCode::UNAUTHORIZED);
    assert_eq!(list(NARROWED_AGENT).await, StatusCode::FORBIDDEN);
    for seconds in [0, 134] {
        pass_time(Duration::from_secs(seconds)).await;
        assert_eq!(list(OUTAGE_AGENT).await, StatusCode::OK);
        rechecks_finish(&state).await;
    }
    pass_time(Duration::from_secs(1)).await;
    assert_eq!(list(OUTAGE_AGENT).await, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn an_agent_changes_something_only_on_an_answer_from_the_last_fifteen_seconds() {
    let (state, app) = signed_in_app().await;
    let resource = public_mcp_resource().unwrap();
    let send = async |params: Value| {
        let mut body = legacy_call("", json!({}));
        body["params"] = params;
        rpc(&app, Some(OWNER_AGENT), body).await.status()
    };
    let call = async |tool: &str| send(json!({ "name": tool, "arguments": {} })).await;
    grant(
        &state,
        OWNER_AGENT,
        TEST_CLERK_USER_ID,
        &["read", "theme:publish"],
        &resource,
    );
    assert_eq!(call("theme_clear").await, StatusCode::OK);
    script_clerk_answer(
        &state,
        OWNER_AGENT,
        ClerkOAuthTokenCheck::Unavailable("Clerk answered 503".into()),
    );

    pass_time(Duration::from_secs(15)).await;
    for change in [
        json!({ "name": "theme_clear", "arguments": {} }),
        json!(["theme_clear", {}]),
    ] {
        assert_eq!(send(change).await, StatusCode::SERVICE_UNAVAILABLE);
    }
    assert_eq!(call("repo_list").await, StatusCode::OK);
    rechecks_finish(&state).await;

    script_clerk_answer(&state, OWNER_AGENT, ClerkOAuthTokenCheck::Inactive);
    assert_eq!(call("theme_clear").await, StatusCode::UNAUTHORIZED);
    assert_eq!(call("repo_list").await, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_late_recheck_does_not_bring_back_a_forgotten_agent_token() {
    let state = AppState::test_state();
    let token = OWNER_AGENT.trim_start_matches("Bearer ");
    let now = unix_now();
    let verify = async || verified_agent_token(&state, token, now, false).await;
    grant(
        &state,
        OWNER_AGENT,
        TEST_CLERK_USER_ID,
        &["read"],
        "resource",
    );
    verify().await.unwrap();

    pass_time(Duration::from_secs(15)).await;
    let clerk = scripted_clerk(&state);
    let slow_clerk = clerk.oauth_replies.lock().await;
    verify().await.unwrap();
    while clerk.oauth_checks.lock().unwrap().len() < 2 {
        tokio::task::yield_now().await;
    }
    script_clerk_answer(&state, OWNER_AGENT, ClerkOAuthTokenCheck::Inactive);
    state.auth_cache.reset(true);
    drop(slow_clerk);
    rechecks_finish(&state).await;

    script_clerk_answer(
        &state,
        OWNER_AGENT,
        ClerkOAuthTokenCheck::Unavailable("Clerk answered 503".into()),
    );
    let forgotten = verify().await.unwrap_err();
    assert_eq!(forgotten.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn a_remembered_agent_token_is_refused_once_it_expires() {
    let state = AppState::test_state();
    let now = unix_now();
    grant_until(
        &state,
        OWNER_AGENT,
        TEST_CLERK_USER_ID,
        &["read"],
        "resource",
        Some(now + 60),
    );
    let token = OWNER_AGENT.trim_start_matches("Bearer ");
    verified_agent_token(&state, token, now, false)
        .await
        .unwrap();
    script_clerk_answer(&state, OWNER_AGENT, ClerkOAuthTokenCheck::Inactive);

    verified_agent_token(&state, token, now + 59, false)
        .await
        .unwrap();
    let expired = verified_agent_token(&state, token, now + 60, false).await;
    assert_eq!(expired.unwrap_err().status(), StatusCode::UNAUTHORIZED);
}
