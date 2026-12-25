use super::*;
use crate::background_work::BackgroundWork;
use axum::{Json, Router, extract::State, response::IntoResponse, routing::get};
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};
use tokio::{net::TcpListener, task::JoinHandle, time::Duration};

#[derive(Clone)]
struct MockJwksState {
    response: Arc<Mutex<MockJwksResponse>>,
    requests: Arc<AtomicUsize>,
}

struct MockJwksResponse {
    keys: Option<JwkSet>,
    delay: Duration,
}

struct MockJwksServer {
    url: String,
    state: MockJwksState,
    task: JoinHandle<()>,
}

impl MockJwksServer {
    async fn start(keys: JwkSet) -> Self {
        let state = MockJwksState {
            response: Arc::new(Mutex::new(MockJwksResponse {
                keys: Some(keys),
                delay: Duration::ZERO,
            })),
            requests: Arc::new(AtomicUsize::new(0)),
        };
        let app = Router::new()
            .route("/jwks", get(mock_jwks))
            .with_state(state.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Self {
            url: format!("http://{address}/jwks"),
            state,
            task,
        }
    }

    fn respond_with(&self, keys: Option<JwkSet>) {
        self.state.response.lock().unwrap().keys = keys;
    }

    fn stop_answering(&self) {
        self.state.response.lock().unwrap().delay = Duration::MAX;
    }

    fn request_count(&self) -> usize {
        self.state.requests.load(Ordering::SeqCst)
    }

    async fn wait_for_requests(&self, count: usize) {
        while self.request_count() < count {
            tokio::task::yield_now().await;
        }
    }
}

impl Drop for MockJwksServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn mock_jwks(State(state): State<MockJwksState>) -> axum::response::Response {
    state.requests.fetch_add(1, Ordering::SeqCst);
    let (keys, delay) = {
        let response = state.response.lock().unwrap();
        (response.keys.clone(), response.delay)
    };
    tokio::time::sleep(delay).await;
    match keys {
        Some(keys) => Json(keys).into_response(),
        None => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

fn rotated_jwks() -> JwkSet {
    let mut keys = test_jwks();
    keys.keys[0].common.key_id = Some("rotated-key".to_string());
    keys
}

fn token_signed_with(kid: &str) -> String {
    token_signed_with_header(test_header(kid))
}

fn token_with_clerk_header_extras() -> String {
    let mut header = test_header("test-key");
    header.extras.insert("cat", "cl_B7d4PD111AAA");
    header.extras.insert("oiat", 1_794_593_136_u64);
    token_signed_with_header(header)
}

fn token_signed_with_header(header: Header) -> String {
    sign_claims_with_header(
        serde_json::json!({
            "iss": TEST_CLERK_ISSUER,
            "exp": unix_now() + 300,
            "sub": TEST_CLERK_USER_ID,
            "email": TEST_OWNER_EMAIL,
            "email_verified": true,
            "azp": LOCAL_APP_ORIGIN,
            "aud": TEST_CLERK_AUDIENCE,
        }),
        header,
    )
}

fn verifier_for(
    server: &MockJwksServer,
    fresh_for: Duration,
    stale_for: Duration,
) -> ClerkVerifier {
    verifier_with_unknown_key_cooldown(server, fresh_for, stale_for, Duration::ZERO)
}

fn verifier_with_unknown_key_cooldown(
    server: &MockJwksServer,
    fresh_for: Duration,
    stale_for: Duration,
    unknown_key_refresh_cooldown: Duration,
) -> ClerkVerifier {
    ClerkVerifier::new_with_cache_timing(
        Some(TEST_CLERK_ISSUER.to_string()),
        Some(server.url.clone()),
        test_clerk_policy(),
        fresh_for,
        stale_for,
        unknown_key_refresh_cooldown,
    )
}

async fn verify_with_cached_jwks(
    jwt: &str,
    issuer: &str,
    policy: ClerkTokenPolicy,
) -> Result<ClerkIdentity, crate::error::ApiError> {
    let verifier = ClerkVerifier::new_with_policy(Some(issuer.to_string()), None, policy);
    verifier.cache_jwks_for_tests(test_jwks());
    verifier.verify(jwt).await
}

#[tokio::test]
async fn clerk_tokens_verify_issuer_identity_origin_and_audience() {
    let audience = || serde_json::json!(TEST_CLERK_AUDIENCE);
    for (label, jwt, issuer, policy, verifies) in [
        (
            "configured audience",
            token_with_audience(TEST_CLERK_USER_ID, audience()),
            TEST_CLERK_ISSUER,
            test_clerk_policy(),
            true,
        ),
        (
            "audience without an audience policy",
            token_with_audience(TEST_CLERK_USER_ID, audience()),
            TEST_CLERK_ISSUER,
            ClerkTokenPolicy::default(),
            true,
        ),
        (
            "one of several audiences",
            token_with_audience(
                TEST_CLERK_USER_ID,
                serde_json::json!(["other", TEST_CLERK_AUDIENCE]),
            ),
            TEST_CLERK_ISSUER,
            test_clerk_policy(),
            true,
        ),
        (
            "header with Clerk's numeric extras",
            token_with_clerk_header_extras(),
            TEST_CLERK_ISSUER,
            test_clerk_policy(),
            true,
        ),
        (
            "another issuer",
            token_with_audience(TEST_CLERK_USER_ID, audience()),
            "https://other.example",
            test_clerk_policy(),
            false,
        ),
        (
            "missing required claims",
            token_without_required_claims(),
            TEST_CLERK_ISSUER,
            test_clerk_policy(),
            false,
        ),
        (
            "empty subject",
            token_with_audience("", audience()),
            TEST_CLERK_ISSUER,
            test_clerk_policy(),
            false,
        ),
        (
            "untrusted origin",
            token_for_claims(
                TEST_CLERK_USER_ID,
                Some(TEST_OWNER_EMAIL.to_string()),
                true,
                Some("https://evil.example"),
                Some(audience()),
            ),
            TEST_CLERK_ISSUER,
            test_clerk_policy(),
            false,
        ),
        (
            "no audience under the default policy",
            token(TEST_CLERK_USER_ID, true),
            TEST_CLERK_ISSUER,
            ClerkTokenPolicy::default(),
            false,
        ),
        (
            "another audience",
            token_with_audience(TEST_CLERK_USER_ID, serde_json::json!("other")),
            TEST_CLERK_ISSUER,
            test_clerk_policy(),
            false,
        ),
    ] {
        let result = verify_with_cached_jwks(&jwt, issuer, policy).await;
        if verifies {
            let identity = result.unwrap_or_else(|error| panic!("{label}: {error:?}"));
            assert_eq!(identity.subject, TEST_CLERK_USER_ID, "{label}");
            assert_eq!(identity.email.as_deref(), Some(TEST_OWNER_EMAIL), "{label}");
            assert!(identity.email_verified, "{label}");
        } else {
            assert_eq!(
                result.unwrap_err().kind,
                crate::error::ErrorKind::Unauthorized,
                "{label}"
            );
        }
    }
}

#[tokio::test]
async fn clerk_verifier_refreshes_once_for_a_rotated_signing_key() {
    let server = MockJwksServer::start(test_jwks()).await;
    let verifier = verifier_for(&server, Duration::from_secs(60), Duration::from_secs(60));

    verifier
        .verify(&token_signed_with("test-key"))
        .await
        .unwrap();
    server.respond_with(Some(rotated_jwks()));
    let identity = verifier
        .verify(&token_signed_with("rotated-key"))
        .await
        .unwrap();

    assert_eq!(identity.subject, TEST_CLERK_USER_ID);
    assert_eq!(server.request_count(), 2);
}

#[tokio::test]
async fn clerk_verifier_stops_trusting_a_removed_key_after_freshness_expires() {
    let server = MockJwksServer::start(test_jwks()).await;
    let verifier = verifier_for(&server, Duration::ZERO, Duration::from_secs(60));
    let old_token = token_signed_with("test-key");

    verifier.verify(&old_token).await.unwrap();
    server.respond_with(Some(rotated_jwks()));
    let error = verifier.verify(&old_token).await.unwrap_err();

    assert_eq!(error.kind, crate::error::ErrorKind::Unauthorized);
    assert_eq!(server.request_count(), 2);
}

#[tokio::test]
async fn background_refresh_fetches_clerk_keys_before_any_caller_and_never_blocks_one() {
    let server = MockJwksServer::start(test_jwks()).await;
    let mut state = AppState::test_state();
    state.clerk = verifier_for(&server, Duration::from_secs(60), Duration::ZERO);
    let current_token = token_signed_with("test-key");

    let mut work = BackgroundWork::new(&state);
    work.start_clerk_key_refresh();
    while !state.clerk.has_keys_for_tests() {
        tokio::task::yield_now().await;
    }
    state.clerk.verify(&current_token).await.unwrap();
    assert_eq!(server.request_count(), 1);
    work.shutdown().await;

    server.stop_answering();
    let verifier = state.clerk.clone();
    let refresh = tokio::spawn(async move { verifier.refresh_signing_keys().await });
    server.wait_for_requests(2).await;
    let callers = std::iter::repeat_with(|| state.clerk.verify(&current_token)).take(20);
    for identity in futures_util::future::join_all(callers).await {
        assert_eq!(identity.unwrap().subject, TEST_CLERK_USER_ID);
    }
    assert!(!refresh.is_finished());
    assert_eq!(server.request_count(), 2);
    refresh.abort();
}

#[tokio::test]
async fn a_background_refresh_never_turns_a_caller_away() {
    let server = MockJwksServer::start(test_jwks()).await;
    let verifier = verifier_for(&server, Duration::from_secs(60), Duration::from_secs(60));

    server.respond_with(None);
    verifier.refresh_signing_keys().await.unwrap_err();
    server.respond_with(Some(test_jwks()));
    verifier
        .verify(&token_signed_with("test-key"))
        .await
        .unwrap();

    verifier.refresh_signing_keys().await.unwrap();
    server.respond_with(Some(rotated_jwks()));
    verifier
        .verify(&token_signed_with("rotated-key"))
        .await
        .unwrap();
}

#[tokio::test]
async fn shutdown_does_not_wait_for_a_silent_clerk() {
    let server = MockJwksServer::start(test_jwks()).await;
    server.stop_answering();
    let mut state = AppState::test_state();
    state.clerk = verifier_for(&server, Duration::from_secs(60), Duration::ZERO);

    let mut work = BackgroundWork::new(&state);
    work.start_clerk_key_refresh();
    server.wait_for_requests(1).await;
    tokio::time::timeout(Duration::from_secs(1), work.shutdown())
        .await
        .unwrap();
}

#[tokio::test]
async fn background_refresh_stops_trusting_a_removed_key_within_its_freshness_window() {
    let server = MockJwksServer::start(test_jwks()).await;
    let verifier = verifier_for(&server, Duration::from_secs(60), Duration::ZERO);
    verifier
        .verify(&token_signed_with("test-key"))
        .await
        .unwrap();

    server.respond_with(Some(rotated_jwks()));
    verifier.refresh_signing_keys().await.unwrap();

    let error = verifier
        .verify(&token_signed_with("test-key"))
        .await
        .unwrap_err();
    assert_eq!(error.kind, crate::error::ErrorKind::Unauthorized);
    verifier
        .verify(&token_signed_with("rotated-key"))
        .await
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn failing_refreshes_keep_a_key_trusted_for_at_most_ten_minutes() {
    let issuer = Some(TEST_CLERK_ISSUER.to_string());
    let verifier = ClerkVerifier::new_with_policy(issuer, None, test_clerk_policy());
    verifier.cache_jwks_for_tests(test_jwks());
    let old_token = token_signed_with("test-key");

    for _ in 0..599 {
        tokio::time::advance(Duration::from_secs(1)).await;
        verifier.refresh_signing_keys().await.unwrap_err();
        verifier.verify(&old_token).await.unwrap();
    }
    tokio::time::advance(Duration::from_secs(1)).await;

    let error = verifier.verify(&old_token).await.unwrap_err();
    assert_eq!(error.kind, crate::error::ErrorKind::ServiceUnavailable);
}

fn token_without_required_claims() -> String {
    sign_claims(serde_json::json!({
        "exp": unix_now() + 300,
        "email": TEST_OWNER_EMAIL,
        "email_verified": true,
    }))
}
