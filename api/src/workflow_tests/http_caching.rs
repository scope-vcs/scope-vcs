use super::*;
use axum::http::{
    HeaderName,
    header::{ACCEPT_ENCODING, CACHE_CONTROL, CONTENT_ENCODING, ETAG, IF_NONE_MATCH, VARY},
};
use std::io::Read;

const REPO: &str = "/v1/repos/owner/repo";
const FILES: &str = "/v1/repos/owner/repo/files";

async fn get(app: &axum::Router, uri: &str, headers: &[(HeaderName, &str)]) -> Response {
    let mut call = app.get(uri, &bearer_header());
    for (name, value) in headers {
        call = call.header(name, value);
    }
    call.await
}

async fn body(response: Response) -> Vec<u8> {
    to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap()
        .to_vec()
}

fn header<'a>(response: &'a Response, name: &HeaderName) -> Option<&'a str> {
    response
        .headers()
        .get(name)
        .map(|value| value.to_str().unwrap())
}

fn varies_on_encoding(response: &Response) -> bool {
    response
        .headers()
        .get_all(VARY)
        .iter()
        .any(|value| value.to_str().unwrap().contains("accept-encoding"))
}

fn decode(encoding: &str, bytes: &[u8]) -> Vec<u8> {
    let mut decoded = Vec::new();
    match encoding {
        "zstd" => return zstd::decode_all(bytes).unwrap(),
        "gzip" => flate2::read::GzDecoder::new(bytes)
            .read_to_end(&mut decoded)
            .unwrap(),
        other => panic!("unexpected encoding {other}"),
    };
    decoded
}

fn assert_weak_etag(etag: &str) {
    let hex = etag
        .strip_prefix("W/\"")
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or_else(|| panic!("not a weak ETag: {etag}"));
    assert_eq!(hex.len(), 32, "{etag}");
    assert!(hex.bytes().all(|byte| byte.is_ascii_hexdigit()), "{etag}");
}

async fn router_with_many_files() -> axum::Router {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let paths = (0..48)
        .map(|index| format!("/src/module_{index:02}/component_with_a_descriptive_name.rs"))
        .collect::<Vec<_>>();
    let files = paths
        .iter()
        .map(|path| (path.as_str(), "pub fn component() {}\n"))
        .collect::<Vec<_>>();
    seed_main(&state, "initial", &files).await;
    router(state)
}

#[tokio::test]
async fn json_reads_negotiate_zstd_and_gzip_above_one_kib() {
    let app = router_with_many_files().await;
    let identity = get(&app, FILES, &[]).await;
    assert_eq!(identity.status(), StatusCode::OK);
    assert_eq!(header(&identity, &CONTENT_ENCODING), None);
    assert!(varies_on_encoding(&identity));
    let etag = header(&identity, &ETAG).unwrap().to_string();
    let plain = body(identity).await;
    assert!(plain.len() >= 1024, "fixture is only {} bytes", plain.len());

    for (accept, expected) in [
        ("zstd", Some("zstd")),
        ("gzip", Some("gzip")),
        ("gzip, br, zstd", Some("zstd")),
        ("gzip;q=1, zstd;q=0.5", Some("gzip")),
        ("zstd;q=0, gzip;q=0", None),
        ("identity", None),
        ("gzip", Some("gzip")),
        ("zstd", Some("zstd")),
    ] {
        let response = get(&app, FILES, &[(ACCEPT_ENCODING, accept)]).await;
        assert_eq!(response.status(), StatusCode::OK, "{accept}");
        assert_eq!(header(&response, &CONTENT_ENCODING), expected, "{accept}");
        assert!(varies_on_encoding(&response), "{accept}");
        assert_eq!(header(&response, &ETAG), Some(etag.as_str()), "{accept}");
        let bytes = body(response).await;
        match expected {
            Some(encoding) => {
                assert!(bytes.len() < plain.len(), "{accept}");
                assert_eq!(decode(encoding, &bytes), plain, "{accept}");
            }
            None => assert_eq!(bytes, plain, "{accept}"),
        }
        let conditions = [(ACCEPT_ENCODING, accept), (IF_NONE_MATCH, etag.as_str())];
        let unchanged = get(&app, FILES, &conditions).await;
        assert_eq!(unchanged.status(), StatusCode::NOT_MODIFIED, "{accept}");
        assert_eq!(header(&unchanged, &CONTENT_ENCODING), None, "{accept}");
        assert!(body(unchanged).await.is_empty(), "{accept}");
    }
}

#[tokio::test]
async fn small_bodies_and_event_streams_are_never_compressed() {
    let app = router_with_many_files().await;
    let accept = [(ACCEPT_ENCODING, "zstd, br, gzip")];

    let health = get(&app, "/healthz", &accept).await;
    assert_eq!(health.status(), StatusCode::OK);
    assert_eq!(header(&health, &CONTENT_ENCODING), None);
    assert_eq!(header(&health, &ETAG), None);
    assert!(!varies_on_encoding(&health));

    let events = get(&app, "/v1/repos/owner/repo/events", &accept).await;
    assert_eq!(events.status(), StatusCode::OK);
    assert!(
        header(&events, &CONTENT_TYPE)
            .unwrap()
            .starts_with("text/event-stream")
    );
    assert_eq!(header(&events, &CONTENT_ENCODING), None);
    assert_eq!(header(&events, &ETAG), None);
}

#[tokio::test]
async fn json_reads_answer_matching_if_none_match_with_304_until_content_changes() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let app = router(state);

    let first = get(&app, REPO, &[]).await;
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(header(&first, &CACHE_CONTROL), Some("private, no-cache"));
    let etag = header(&first, &ETAG).unwrap().to_string();
    assert_weak_etag(&etag);
    let first_body = body(first).await;
    let again = get(&app, REPO, &[]).await;
    assert_eq!(header(&again, &ETAG), Some(etag.as_str()));

    let strong = etag.strip_prefix("W/").unwrap().to_string();
    let listed = format!("\"stale\", {etag}");
    for condition in [etag.as_str(), strong.as_str(), listed.as_str(), "*"] {
        let response = get(
            &app,
            REPO,
            &[
                (IF_NONE_MATCH, condition),
                (ACCEPT_ENCODING, "zstd, br, gzip"),
            ],
        )
        .await;
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED, "{condition}");
        assert_eq!(header(&response, &ETAG), Some(etag.as_str()));
        assert_eq!(header(&response, &CACHE_CONTROL), Some("private, no-cache"));
        assert_eq!(header(&response, &CONTENT_ENCODING), None);
        assert!(body(response).await.is_empty());
    }

    let stale = get(&app, REPO, &[(IF_NONE_MATCH, "W/\"stale\"")]).await;
    assert_eq!(stale.status(), StatusCode::OK);
    assert_eq!(body(stale).await, first_body);

    let head = app
        .request("HEAD", REPO, &bearer_header(), None)
        .header(IF_NONE_MATCH, &etag)
        .await;
    assert_eq!(head.status(), StatusCode::OK);
    assert_eq!(header(&head, &ETAG), None);
    assert!(body(head).await.is_empty());

    let anonymous = app.get(REPO, None).await;
    assert_eq!(anonymous.status(), StatusCode::OK);
    let anonymous_etag = header(&anonymous, &ETAG).unwrap().to_string();
    assert_eq!(
        body(anonymous).await == first_body,
        anonymous_etag == etag,
        "ETags partition exactly by the bytes each viewer receives"
    );

    let patched = app
        .patch(
            "/v1/repos/owner/repo/metadata",
            &bearer_header(),
            serde_json::json!({"description": "Cached reads revalidate"}),
        )
        .header(IF_NONE_MATCH, "*")
        .await;
    assert_eq!(patched.status(), StatusCode::OK);
    assert_eq!(header(&patched, &ETAG), None);
    assert_eq!(header(&patched, &CACHE_CONTROL), None);

    let changed = get(&app, REPO, &[(IF_NONE_MATCH, &etag)]).await;
    assert_eq!(changed.status(), StatusCode::OK);
    let changed_etag = header(&changed, &ETAG).unwrap().to_string();
    assert_weak_etag(&changed_etag);
    assert_ne!(changed_etag, etag);
    assert_eq!(
        response_json(changed).await["description"],
        "Cached reads revalidate"
    );
}

#[tokio::test]
async fn errors_and_writes_are_never_tagged() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let app = router(state);

    let missing = get(&app, "/v1/repos/owner/missing", &[(IF_NONE_MATCH, "*")]).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(header(&missing, &ETAG), None);
    assert_eq!(header(&missing, &CACHE_CONTROL), None);

    let created = app
        .post(
            "/v1/repos/owner/repo/requests",
            &bearer_header(),
            serde_json::json!({"title": "Tagged writes are a bug"}),
        )
        .header(IF_NONE_MATCH, "*")
        .await;
    assert_ne!(created.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(header(&created, &ETAG), None);
}

#[tokio::test]
async fn attachment_limits_keep_their_own_cache_lifetime() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    super::requests::create_owner_request(
        &state,
        "req_cached_limits",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    )
    .await;
    let app = router(state);
    let uri = "/v1/repos/owner/repo/requests/req_cached_limits/attachments/limits";

    let limits = get(&app, uri, &[]).await;
    assert_eq!(limits.status(), StatusCode::OK);
    assert_eq!(
        header(&limits, &CACHE_CONTROL),
        Some("private, max-age=3600")
    );
    assert!(
        limits
            .headers()
            .get_all(VARY)
            .iter()
            .any(|value| value.to_str().unwrap().contains("authorization"))
    );
    let etag = header(&limits, &ETAG).unwrap().to_string();
    assert_weak_etag(&etag);

    let not_modified = get(&app, uri, &[(IF_NONE_MATCH, &etag)]).await;
    assert_eq!(not_modified.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(
        header(&not_modified, &CACHE_CONTROL),
        Some("private, max-age=3600")
    );
    assert!(
        not_modified
            .headers()
            .get_all(VARY)
            .iter()
            .any(|value| value.to_str().unwrap().contains("authorization"))
    );
}

#[tokio::test]
async fn per_viewer_attention_changes_invalidate_the_queue_etag() {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    super::requests::create_owner_request(
        &state,
        "req_attention_etag",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    )
    .await;
    let app = router(state.clone());
    app.post(
        "/v1/repos/owner/repo/requests/req_attention_etag/submit",
        &bearer_header(),
        serde_json::json!({}),
    )
    .expect_status(StatusCode::OK)
    .await;
    let uri = "/v1/repos/owner/repo/requests/queue?section=active";
    let initial = get(&app, uri, &[]).await;
    assert_eq!(initial.status(), StatusCode::OK);
    let etag = header(&initial, &ETAG).unwrap().to_string();
    let initial_json: serde_json::Value = serde_json::from_slice(&body(initial).await).unwrap();
    let activity_version = initial_json["requests"][0]["attention"]["activity_version"]
        .as_u64()
        .unwrap();

    let unchanged = get(&app, uri, &[(IF_NONE_MATCH, &etag)]).await;
    assert_eq!(unchanged.status(), StatusCode::NOT_MODIFIED);

    let change_version = |state: AppState| async move {
        find_repo(&state, TEST_REPO_OWNER, TEST_REPO_NAME)
            .await
            .unwrap()
            .record
            .change_version
    };
    let before = change_version(state.clone()).await;
    app.put(
        "/v1/repos/owner/repo/requests/req_attention_etag/attention",
        &bearer_header(),
        serde_json::json!({
            "action": "claim",
            "expected_activity_version": activity_version
        }),
    )
    .expect_status(StatusCode::OK)
    .await;
    assert_eq!(change_version(state).await, before);

    let claimed = get(&app, uri, &[(IF_NONE_MATCH, &etag)]).await;
    assert_eq!(claimed.status(), StatusCode::OK);
    assert_ne!(header(&claimed, &ETAG).unwrap(), etag);
    let claimed_json: serde_json::Value = serde_json::from_slice(&body(claimed).await).unwrap();
    assert_eq!(
        claimed_json["requests"][0]["attention"]["reason"],
        "claimed"
    );
}
