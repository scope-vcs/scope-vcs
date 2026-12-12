use super::*;

#[tokio::test]
async fn cli_device_login_exchanges_browser_auth_for_cli_token() {
    let state = test_state_with_jwks();
    let app = router(state.clone());

    let start = app.post("/v1/cli/device-login", None, None).ok().await;
    let device_code = start["device_code"].as_str().unwrap();
    let user_code = start["user_code"].as_str().unwrap();
    assert!(device_code.starts_with("scope_device_"));
    assert_eq!(user_code.len(), 16);
    assert_eq!(
        start["verification_url"].as_str().unwrap(),
        format!("{LOCAL_APP_ORIGIN}/cli-login")
    );
    let poll = || {
        app.post(
            format!("/v1/cli/device-login/{device_code}/poll"),
            None,
            None,
        )
    };

    let pending = poll().ok().await;
    assert_eq!(pending["status"], "Pending");
    assert!(pending["session_token"].is_null());

    app.post(
        format!("/v1/cli/device-login/{user_code}/complete"),
        &bearer_header(),
        None,
    )
    .expect_status(StatusCode::OK)
    .await;

    let authorized = poll().ok().await;
    assert_eq!(authorized["status"], "Complete");
    assert_eq!(authorized["identity"]["user_id"], test_owner_id());
    let cli_token = authorized["session_token"].as_str().unwrap();
    assert!(cli_token.starts_with(CLI_SESSION_TOKEN_PREFIX));

    poll().expect_status(StatusCode::CONFLICT).await;

    app.get("/v1/session", &format!("Bearer {cli_token}"))
        .expect_status(StatusCode::OK)
        .await;
}
