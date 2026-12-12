use super::*;

const LOOPBACK_CALLBACK: &str = "http://127.0.0.1:49152/scope-cli-callback";

#[tokio::test]
async fn cli_browser_login_exchanges_local_callback_for_cli_token() {
    let app = router(test_state_with_jwks());
    let start = app
        .post(
            "/v1/cli/browser-login",
            None,
            serde_json::json!({"callback_url": LOOPBACK_CALLBACK}),
        )
        .ok()
        .await;
    let request_id = start["request_id"].as_str().unwrap();
    let request_secret = start["request_secret"].as_str().unwrap();
    assert!(request_id.starts_with("cli_browser_"));
    assert!(request_secret.starts_with("scope_browser_"));
    let authorization_url = start["authorization_url"].as_str().unwrap();
    assert!(authorization_url.starts_with(&format!("{LOCAL_APP_ORIGIN}/cli-login?")));
    assert!(authorization_url.contains(request_id));
    assert!(!authorization_url.contains(request_secret));

    let complete = app
        .post(
            format!("/v1/cli/browser-login/{request_id}/complete"),
            &bearer_header(),
            None,
        )
        .ok()
        .await;
    let callback_url = reqwest::Url::parse(complete["callback_url"].as_str().unwrap()).unwrap();
    assert_eq!(callback_url.scheme(), "http");
    assert_eq!(callback_url.host_str(), Some("127.0.0.1"));
    assert_eq!(callback_url.port(), Some(49152));
    let query = callback_url
        .query_pairs()
        .into_owned()
        .collect::<BTreeMap<_, _>>();
    assert_eq!(query.get("request_id").unwrap(), request_id);
    let callback_code = query.get("code").unwrap();
    assert!(callback_code.starts_with("scope_callback_"));

    let exchange = || {
        app.post(
            format!("/v1/cli/browser-login/{request_id}/exchange"),
            None,
            serde_json::json!({"request_secret": request_secret, "callback_code": callback_code}),
        )
    };
    let exchanged = exchange().ok().await;
    let cli_token = exchanged["session_token"].as_str().unwrap();
    assert!(cli_token.starts_with(CLI_SESSION_TOKEN_PREFIX));
    let cli_bearer = format!("Bearer {cli_token}");

    app.get("/v1/session", &cli_bearer)
        .expect_status(StatusCode::OK)
        .await;
    assert_eq!(exchanged["identity"]["user_id"], test_owner_id());

    exchange().expect_status(StatusCode::CONFLICT).await;

    app.get("/v1/session", &cli_bearer)
        .expect_status(StatusCode::OK)
        .await;
}

#[tokio::test]
async fn cli_browser_login_rejects_non_loopback_callbacks() {
    let app = router(test_state_with_jwks());
    for callback in [
        "https://scopevcs.com/callback",
        "http://127.0.0.1:49152/other",
        "http://127.0.0.1:49152/scope-cli-callback?next=/other",
    ] {
        app.post(
            "/v1/cli/browser-login",
            None,
            serde_json::json!({"callback_url": callback}),
        )
        .expect_status(StatusCode::BAD_REQUEST)
        .await;
    }
}

#[tokio::test]
async fn cli_exchange_grant_is_single_use_and_sessions_are_revocable() {
    let state = test_state_with_jwks();
    let app = router(state.clone());

    let grant = app
        .post("/v1/cli/exchange-grants", &bearer_header(), None)
        .ok()
        .await;
    let exchange_token = grant["exchange_token"].as_str().unwrap();
    assert!(exchange_token.starts_with("scope_otc_"));

    let exchange = || {
        app.post(
            "/v1/cli/exchange-grants/exchange",
            None,
            serde_json::json!({"exchange_token": exchange_token}),
        )
    };
    let exchanged = exchange().ok().await;
    let cli_token = exchanged["session_token"].as_str().unwrap();
    assert!(cli_token.starts_with(CLI_SESSION_TOKEN_PREFIX));
    let cli_bearer = format!("Bearer {cli_token}");

    exchange().expect_status(StatusCode::CONFLICT).await;

    let sessions = app.get("/v1/cli/sessions", &bearer_header()).ok().await;
    let session_id = sessions["sessions"][0]["id"].as_str().unwrap();
    assert_eq!(
        sessions["sessions"][0]["last_used_at_unix"],
        serde_json::Value::Null
    );
    app.get("/v1/session", &cli_bearer)
        .expect_status(StatusCode::OK)
        .await;

    let user = state
        .cli_auth()
        .verify_session_token(cli_token, unix_now())
        .await
        .unwrap();
    state
        .cli_auth()
        .revoke_session_for_user(&user, session_id, unix_now())
        .await
        .unwrap();
    app.get("/v1/session", &cli_bearer)
        .expect_status(StatusCode::UNAUTHORIZED)
        .await;

    app.delete(format!("/v1/cli/sessions/{session_id}"), &bearer_header())
        .expect_status(StatusCode::NOT_FOUND)
        .await;
}

#[tokio::test]
async fn rotated_cli_tokens_work_briefly_and_their_reuse_after_that_revokes_the_session() {
    use scope_domain::account::cli_auth::{
        CLI_SESSION_IDLE_EXPIRY_SECS, CLI_SESSION_TOKEN_ROTATION_AGE_SECS,
        CLI_SESSION_TOKEN_SECRET_BYTES, CliSessionSecret,
    };
    let state = test_state_with_jwks();
    let app = router(state.clone());
    let service = state.cli_auth();
    let next_day = unix_now() + CLI_SESSION_TOKEN_ROTATION_AGE_SECS + 60;
    let grant = app
        .post("/v1/cli/exchange-grants", &bearer_header(), None)
        .json()
        .await;
    let first = app
        .post(
            "/v1/cli/exchange-grants/exchange",
            None,
            serde_json::json!({"exchange_token": grant["exchange_token"]}),
        )
        .json()
        .await["session_token"]
        .as_str()
        .unwrap()
        .to_string();
    let proposal =
        |byte: u8| CliSessionSecret::from_random_bytes([byte; CLI_SESSION_TOKEN_SECRET_BYTES]);
    let bearer = |token: &str| format!("Bearer {token}");
    let session_status = |token: &str| app.get("/v1/session", &bearer(token)).status();
    let rotate = |token: &str, proposed: &str| {
        app.post(
            "/v1/cli/session/rotation",
            &bearer(token),
            serde_json::json!({ "session_token": proposed }),
        )
        .status()
    };

    let fresh = app.get("/v1/cli/session", &bearer(&first)).json().await;
    assert_eq!(fresh["token_rotation_due"], false);
    assert!(
        service
            .session_status(&first, next_day)
            .await
            .unwrap()
            .token_rotation_due
    );

    let second = proposal(2).into_string();
    assert_eq!(
        rotate(&first, "scope_cli_short").await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(rotate(&first, &first).await, StatusCode::BAD_REQUEST);
    assert_eq!(rotate(&first, &second).await, StatusCode::NO_CONTENT);
    for token in [&second, &first] {
        assert_eq!(session_status(token).await, StatusCode::OK);
    }
    assert_eq!(rotate(&first, &second).await, StatusCode::NO_CONTENT);
    assert_eq!(
        rotate(&first, &proposal(3).into_string()).await,
        StatusCode::CONFLICT
    );
    assert_eq!(rotate(&second, &first).await, StatusCode::BAD_REQUEST);

    let third = proposal(3);
    let rotation = service
        .rotate_session_token(&second, &third, next_day)
        .await
        .unwrap();
    assert_eq!(
        rotation.expires_at_unix,
        next_day + CLI_SESSION_IDLE_EXPIRY_SECS
    );
    let sessions = app.get("/v1/cli/sessions", &bearer_header()).json().await;
    assert_eq!(
        sessions["sessions"][0]["expires_at_unix"],
        rotation.expires_at_unix
    );

    service
        .verify_session_token(third.as_str(), next_day)
        .await
        .unwrap();
    let reuse = service.verify_session_token(&first, next_day).await;
    assert_eq!(
        reuse.unwrap_err().kind,
        crate::error::ErrorKind::Unauthorized
    );
    assert_eq!(
        session_status(third.as_str()).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        rotate(third.as_str(), &proposal(4).into_string()).await,
        StatusCode::UNAUTHORIZED
    );
}
