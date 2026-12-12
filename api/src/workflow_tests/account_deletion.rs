use super::*;
use crate::{
    clerk_backend::ClerkUserDeletion, use_cases::account_deletion::delete_due_clerk_users,
};

#[tokio::test]
async fn deleting_the_account_ends_its_sessions_and_then_its_clerk_user() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let app = router(state.clone());
    let cli = cli_bearer(&app).await;
    for bearer in [&cli, &bearer_header()] {
        app.get("/v1/session", bearer)
            .expect_status(StatusCode::OK)
            .await;
    }

    app.delete("/v1/account", &cli)
        .expect_status(StatusCode::UNAUTHORIZED)
        .await;

    app.delete("/v1/account", &bearer_header())
        .expect_status(StatusCode::NO_CONTENT)
        .await;
    assert!(
        find_repo(&state, TEST_REPO_OWNER, TEST_REPO_NAME)
            .await
            .is_err()
    );
    for bearer in [&cli, &bearer_header()] {
        app.get("/v1/session", bearer)
            .expect_status(StatusCode::UNAUTHORIZED)
            .await;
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
    app.get("/v1/session", &bearer_header())
        .expect_status(StatusCode::UNAUTHORIZED)
        .await;
}
