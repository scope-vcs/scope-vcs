use super::*;
use crate::{
    clerk_backend::ClerkUserDeletion, use_cases::clerk_user_deletion::delete_due_clerk_users,
};

async fn request(app: &axum::Router, method: &str, path: &str, bearer: &str) -> Response {
    api_request(app.clone(), method, path, Some(bearer), None).await
}

#[tokio::test]
async fn deleting_the_account_ends_its_sessions_and_then_its_clerk_user() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let app = router(state.clone());
    let cli = cli_bearer(&app).await;
    for bearer in [&cli, &bearer_header()] {
        let session = request(&app, "GET", "/v1/session", bearer).await;
        assert_eq!(session.status(), StatusCode::OK);
    }

    let from_cli = request(&app, "DELETE", "/v1/account", &cli).await;
    assert_eq!(from_cli.status(), StatusCode::UNAUTHORIZED);

    let deleted = request(&app, "DELETE", "/v1/account", &bearer_header()).await;
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    assert!(
        find_repo(&state, TEST_REPO_OWNER, TEST_REPO_NAME)
            .await
            .is_err()
    );
    for bearer in [&cli, &bearer_header()] {
        let session = request(&app, "GET", "/v1/session", bearer).await;
        assert_eq!(session.status(), StatusCode::UNAUTHORIZED);
    }

    let clerk = scripted_clerk(&state);
    clerk
        .scripted
        .lock()
        .unwrap()
        .push_back(ClerkUserDeletion::Retry("Clerk answered 503".into()));
    let now = unix_now();
    for (at, claimed) in [(now, 1), (now + 29, 0), (now + 31, 1), (now + 3600, 0)] {
        assert_eq!(
            delete_due_clerk_users(&state, &move || Ok(at))
                .await
                .unwrap(),
            claimed,
            "at +{}",
            at - now
        );
    }
    assert_eq!(
        *clerk.attempts.lock().unwrap(),
        [TEST_CLERK_USER_ID, TEST_CLERK_USER_ID]
    );
    let session = request(&app, "GET", "/v1/session", &bearer_header()).await;
    assert_eq!(session.status(), StatusCode::UNAUTHORIZED);
}
