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
async fn cli_login_starts_are_rate_limited() {
    let browser_body = serde_json::json!({"callback_url": LOOPBACK_CALLBACK}).to_string();
    for (route, body, max_starts) in [
        (
            "/v1/cli/browser-login",
            Some(browser_body.as_str()),
            scope_domain::account::cli_auth::MAX_BROWSER_LOGIN_STARTS_PER_WINDOW,
        ),
        (
            "/v1/cli/device-login",
            None,
            scope_domain::account::cli_auth::MAX_DEVICE_LOGIN_STARTS_PER_WINDOW,
        ),
    ] {
        let app = router(test_state_with_jwks());
        let start_from = |host: u64| {
            let request = Request::builder()
                .method("POST")
                .uri(route)
                .header("x-real-ip", format!("203.0.113.{host}"))
                .header(CONTENT_TYPE, "application/json")
                .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
                .unwrap();
            app.clone().oneshot(request)
        };
        for host in 0..max_starts {
            let response = start_from(host).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{route}");
        }

        let response = start_from(max_starts).await.unwrap();
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS, "{route}");
        assert!(!response.headers().contains_key("retry-after"), "{route}");
    }
}

#[tokio::test]
async fn one_address_cannot_use_up_the_login_starts_shared_by_everyone() {
    let app = router(test_state_with_jwks());
    let start_from = |address: &'static str| {
        let request = Request::builder()
            .method("POST")
            .uri("/v1/cli/device-login")
            .header("x-real-ip", address)
            .body(Body::empty())
            .unwrap();
        app.clone().oneshot(request)
    };
    let mut started = 0;
    while start_from("203.0.113.7").await.unwrap().status() == StatusCode::OK {
        started += 1;
        assert!(
            started < scope_domain::account::cli_auth::MAX_DEVICE_LOGIN_STARTS_PER_WINDOW,
            "one address used every shared login start"
        );
    }
    assert_eq!(
        start_from("203.0.113.8").await.unwrap().status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn cli_exchange_grant_is_single_use_and_sessions_are_revocable() {
    let app = router(test_state_with_jwks());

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

    let revoked = api_request(
        app.clone(),
        "DELETE",
        &format!("/v1/cli/sessions/{session_id}"),
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(revoked.status(), StatusCode::NO_CONTENT);

    let session = api_request(
        app.clone(),
        "GET",
        "/v1/session",
        Some(&format!("Bearer {cli_token}")),
        None,
    )
    .await;
    assert_eq!(session.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn rotated_cli_tokens_work_briefly_and_their_reuse_after_that_revokes_the_session() {
    use scope_domain::account::cli_auth::{
        CLI_SESSION_IDLE_EXPIRY_SECS, CLI_SESSION_TOKEN_ROTATION_AGE_SECS,
        CLI_SESSION_TOKEN_SECRET_BYTES, CliSessionSecret,
    };
    let state = test_state_with_jwks();
    let app = router(state.clone());
    let service = crate::auth::cli::CliAuthService::new(state.metadata.auth());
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

#[tokio::test]
async fn list_cli_sessions_does_not_refresh_clerk_user_snapshot() {
    let state = state_with_clerk_snapshot().await;
    let app = router(state.clone());
    let response = api_request(
        app.clone(),
        "GET",
        "/v1/cli/sessions",
        Some(&bearer_header_for(
            TEST_CLERK_USER_ID,
            "renamed@example.com",
        )),
        None,
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(stored_email(&state).await, TEST_OWNER_EMAIL);
}

#[tokio::test]
async fn cli_exchange_grant_reconciles_clerk_snapshot_before_minting_session() {
    let state = state_with_clerk_snapshot().await;
    let app = router(state.clone());

    let grant = create_exchange_grant(
        &app,
        bearer_header_for(TEST_CLERK_USER_ID, "renamed@example.com"),
    )
    .await;
    assert_eq!(grant.status(), StatusCode::OK);
    let exchange_token = response_json(grant).await["exchange_token"]
        .as_str()
        .unwrap()
        .to_string();

    let exchanged = api_request(
        app.clone(),
        "POST",
        "/v1/cli/exchange-grants/exchange",
        None,
        Some(&serde_json::json!({"exchange_token": &exchange_token}).to_string()),
    )
    .await;
    assert_eq!(exchanged.status(), StatusCode::OK);
    let exchanged = response_json(exchanged).await;
    assert_eq!(exchanged["identity"]["email"], "renamed@example.com");
    let cli_token = exchanged["session_token"].as_str().unwrap();

    let session = api_request(
        app.clone(),
        "GET",
        "/v1/session",
        Some(&format!("Bearer {cli_token}")),
        None,
    )
    .await;
    assert_eq!(session.status(), StatusCode::OK);
    let session = response_json(session).await;
    assert_eq!(session["identity"]["email"], "renamed@example.com");

    assert_eq!(stored_email(&state).await, "renamed@example.com");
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

fn test_clerk_identity() -> ClerkIdentity {
    ClerkIdentity {
        provider: "clerk".to_string(),
        subject: TEST_CLERK_USER_ID.to_string(),
        email: Some(TEST_OWNER_EMAIL.to_string()),
        email_verified: true,
    }
}

async fn state_with_clerk_snapshot() -> AppState {
    let state = test_state_with_jwks();
    let _ = state
        .metadata
        .auth()
        .resolve_clerk_user(&test_clerk_identity())
        .await
        .unwrap();
    state
}

async fn stored_email(state: &AppState) -> String {
    state
        .metadata
        .auth()
        .user_for_tests(&test_owner_id())
        .await
        .unwrap()
        .unwrap()
        .email
}
