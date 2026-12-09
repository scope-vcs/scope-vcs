use super::*;

const LOOPBACK_CALLBACK: &str = "http://127.0.0.1:49152/scope-cli-callback";

#[tokio::test]
async fn cli_browser_login_exchanges_local_callback_for_cli_token() {
    let app = router(test_state_with_jwks());
    let start = api_request(
        app.clone(),
        "POST",
        "/v1/cli/browser-login",
        None,
        Some(&serde_json::json!({"callback_url": LOOPBACK_CALLBACK}).to_string()),
    )
    .await;
    assert_eq!(start.status(), StatusCode::OK);
    let start = response_json(start).await;
    let request_id = start["request_id"].as_str().unwrap();
    let request_secret = start["request_secret"].as_str().unwrap();
    assert!(request_id.starts_with("cli_browser_"));
    assert!(request_secret.starts_with("scope_browser_"));
    let authorization_url = start["authorization_url"].as_str().unwrap();
    assert!(authorization_url.starts_with(&format!("{LOCAL_APP_ORIGIN}/cli-login?")));
    assert!(authorization_url.contains(request_id));
    assert!(!authorization_url.contains(request_secret));

    let complete = api_request(
        app.clone(),
        "POST",
        &format!("/v1/cli/browser-login/{request_id}/complete"),
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(complete.status(), StatusCode::OK);
    let complete = response_json(complete).await;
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

    let exchanged = api_request(
        app.clone(),
        "POST",
        &format!("/v1/cli/browser-login/{}/exchange", request_id),
        None,
        Some(
            &serde_json::json!({"request_secret": request_secret, "callback_code": callback_code})
                .to_string(),
        ),
    )
    .await;
    assert_eq!(exchanged.status(), StatusCode::OK);
    let exchanged = response_json(exchanged).await;
    let cli_token = exchanged["session_token"].as_str().unwrap();
    assert!(cli_token.starts_with(CLI_SESSION_TOKEN_PREFIX));

    let session = api_request(
        app.clone(),
        "GET",
        "/v1/session",
        Some(&format!("Bearer {cli_token}")),
        None,
    )
    .await;
    assert_eq!(session.status(), StatusCode::OK);
    assert_eq!(exchanged["identity"]["user_id"], test_owner_id());

    let consumed = api_request(
        app.clone(),
        "POST",
        &format!("/v1/cli/browser-login/{}/exchange", request_id),
        None,
        Some(
            &serde_json::json!({"request_secret": request_secret, "callback_code": callback_code})
                .to_string(),
        ),
    )
    .await;
    assert_eq!(consumed.status(), StatusCode::CONFLICT);

    let session = api_request(
        app.clone(),
        "GET",
        "/v1/session",
        Some(&format!("Bearer {cli_token}")),
        None,
    )
    .await;
    assert_eq!(session.status(), StatusCode::OK);
}

#[tokio::test]
async fn cli_browser_login_rejects_non_loopback_callbacks() {
    let app = router(test_state_with_jwks());
    for callback in [
        "https://scopevcs.com/callback",
        "http://127.0.0.1:49152/other",
        "http://127.0.0.1:49152/scope-cli-callback?next=/other",
    ] {
        let response = api_request(
            app.clone(),
            "POST",
            "/v1/cli/browser-login",
            None,
            Some(&serde_json::json!({"callback_url": callback}).to_string()),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn cli_exchange_grant_is_single_use_and_sessions_are_revocable() {
    let state = test_state_with_jwks();
    let app = router(state.clone());

    let grant = create_exchange_grant(&app, bearer_header()).await;
    assert_eq!(grant.status(), StatusCode::OK);
    let grant = response_json(grant).await;
    let exchange_token = grant["exchange_token"].as_str().unwrap();
    assert!(exchange_token.starts_with("scope_otc_"));

    let exchanged = api_request(
        app.clone(),
        "POST",
        "/v1/cli/exchange-grants/exchange",
        None,
        Some(&serde_json::json!({"exchange_token": exchange_token}).to_string()),
    )
    .await;
    assert_eq!(exchanged.status(), StatusCode::OK);
    let exchanged = response_json(exchanged).await;
    let cli_token = exchanged["session_token"].as_str().unwrap();
    assert!(cli_token.starts_with(CLI_SESSION_TOKEN_PREFIX));

    let reused = api_request(
        app.clone(),
        "POST",
        "/v1/cli/exchange-grants/exchange",
        None,
        Some(&serde_json::json!({"exchange_token": exchange_token}).to_string()),
    )
    .await;
    assert_eq!(reused.status(), StatusCode::CONFLICT);

    let sessions = api_request(
        app.clone(),
        "GET",
        "/v1/cli/sessions",
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(sessions.status(), StatusCode::OK);
    let sessions = response_json(sessions).await;
    let session_id = sessions["sessions"][0]["id"].as_str().unwrap();
    assert_eq!(
        sessions["sessions"][0]["last_used_at_unix"],
        serde_json::Value::Null
    );
    let session = api_request(
        app.clone(),
        "GET",
        "/v1/session",
        Some(&format!("Bearer {cli_token}")),
        None,
    )
    .await;
    assert_eq!(session.status(), StatusCode::OK);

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
    let session = api_request(
        app.clone(),
        "GET",
        "/v1/session",
        Some(&format!("Bearer {cli_token}")),
        None,
    )
    .await;
    assert_eq!(session.status(), StatusCode::UNAUTHORIZED);

    let revoked_again = api_request(
        app.clone(),
        "DELETE",
        &format!("/v1/cli/sessions/{session_id}"),
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(revoked_again.status(), StatusCode::NOT_FOUND);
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
    let grant = response_json(create_exchange_grant(&app, bearer_header()).await).await;
    let exchanged = api_request(
        app.clone(),
        "POST",
        "/v1/cli/exchange-grants/exchange",
        None,
        Some(&serde_json::json!({"exchange_token": grant["exchange_token"]}).to_string()),
    )
    .await;
    let first = response_json(exchanged).await["session_token"]
        .as_str()
        .unwrap()
        .to_string();
    let proposal =
        |byte: u8| CliSessionSecret::from_random_bytes([byte; CLI_SESSION_TOKEN_SECRET_BYTES]);
    let bearer = |token: &str| format!("Bearer {token}");
    let status_of = |method: &'static str, route: &'static str, token: String| {
        let app = app.clone();
        async move {
            api_request(app, method, route, Some(&bearer(&token)), None)
                .await
                .status()
        }
    };
    let rotate = |token: String, proposed: String| {
        let app = app.clone();
        async move {
            api_request(
                app,
                "POST",
                "/v1/cli/session/rotation",
                Some(&bearer(&token)),
                Some(&serde_json::json!({ "session_token": proposed }).to_string()),
            )
            .await
            .status()
        }
    };

    let fresh = api_request(
        app.clone(),
        "GET",
        "/v1/cli/session",
        Some(&bearer(&first)),
        None,
    )
    .await;
    assert_eq!(response_json(fresh).await["token_rotation_due"], false);
    assert!(
        service
            .session_status(&first, next_day)
            .await
            .unwrap()
            .token_rotation_due
    );

    let second = proposal(2).into_string();
    assert_eq!(
        rotate(first.clone(), "scope_cli_short".to_string()).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        rotate(first.clone(), first.clone()).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        rotate(first.clone(), second.clone()).await,
        StatusCode::NO_CONTENT
    );
    for token in [&second, &first] {
        assert_eq!(
            status_of("GET", "/v1/session", token.clone()).await,
            StatusCode::OK
        );
    }
    assert_eq!(
        rotate(first.clone(), second.clone()).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        rotate(first.clone(), proposal(3).into_string()).await,
        StatusCode::CONFLICT
    );
    assert_eq!(
        rotate(second.clone(), first.clone()).await,
        StatusCode::BAD_REQUEST
    );

    let third = proposal(3);
    let rotation = service
        .rotate_session_token(&second, &third, next_day)
        .await
        .unwrap();
    assert_eq!(
        rotation.expires_at_unix,
        next_day + CLI_SESSION_IDLE_EXPIRY_SECS
    );
    let sessions = api_request(
        app.clone(),
        "GET",
        "/v1/cli/sessions",
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(
        response_json(sessions).await["sessions"][0]["expires_at_unix"],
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
        status_of("GET", "/v1/session", third.as_str().to_string()).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        rotate(third.into_string(), proposal(4).into_string()).await,
        StatusCode::UNAUTHORIZED
    );
}

async fn create_exchange_grant(app: &axum::Router, bearer: String) -> Response {
    api_request(
        (app).clone(),
        "POST",
        "/v1/cli/exchange-grants",
        Some(&bearer),
        None,
    )
    .await
}
