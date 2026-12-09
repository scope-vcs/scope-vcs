use super::*;
use axum::{
    body::to_bytes,
    http::{
        HeaderName,
        header::{IF_RANGE, RANGE},
    },
};
use scope_domain::requests::attachments::RequestMediaChunk;
use scope_storage::MemoryBackend;

async fn fixture() -> (MediaStorage, RequestMediaObject) {
    let storage = MediaStorage::encrypted(Arc::new(MemoryBackend::default()), [9; 32], 4).unwrap();
    let attempt = WriteAttempt::new("att_1", "original", "upload_1").unwrap();
    let part = storage.plan_part(&attempt, 1, b"0123456789").unwrap();
    storage
        .write_part(&part, b"0123456789".to_vec())
        .await
        .unwrap();
    let object = RequestMediaObject {
        media_type: "image/webp".to_string(),
        plaintext_bytes: 10,
        sha256: part.receipt.sha256.clone(),
        chunks: vec![RequestMediaChunk {
            part_number: 1,
            object_key: part.object_key,
            plaintext_offset: 0,
            plaintext_bytes: 10,
            sha256: part.receipt.sha256,
        }],
    };
    (storage, object)
}

async fn conditional_get(
    request: &[(HeaderName, &str)],
    read_permits: usize,
    cache_control: &'static str,
) -> (Response, Arc<Semaphore>, String) {
    let (storage, object) = fixture().await;
    let read_slots = Arc::new(Semaphore::new(read_permits));
    let strong = format!("\"{}\"", object.sha256);
    let mut request_headers = HeaderMap::new();
    for (name, value) in request {
        let value = value.replace("{etag}", &strong);
        request_headers.append(name, HeaderValue::from_str(&value).unwrap());
    }
    let response = respond_with_object(
        &storage,
        &read_slots,
        &object,
        &request_headers,
        Method::GET,
        cache_headers(&object, cache_control).unwrap(),
        None,
    )
    .await
    .unwrap();
    (response, read_slots, strong)
}

#[tokio::test]
async fn full_head_and_partial_responses_emit_expected_headers() {
    let (storage, object) = fixture().await;
    let slots = Arc::new(Semaphore::new(1));
    let full = respond_with_object(
        &storage,
        &slots,
        &object,
        &HeaderMap::new(),
        Method::GET,
        cache_headers(&object, CACHE_CONTROL_NO_STORE).unwrap(),
        Some("shot \"1\".png"),
    )
    .await
    .unwrap();
    assert_eq!(full.status(), StatusCode::OK);
    assert_eq!(full.headers()[CACHE_CONTROL], CACHE_CONTROL_NO_STORE);
    assert_eq!(full.headers()[CONTENT_LENGTH], "10");
    assert_eq!(
        full.headers()[CONTENT_DISPOSITION],
        "attachment; filename=\"shot _1_.png\"; filename*=UTF-8''shot%20%221%22.png"
    );
    assert_eq!(to_bytes(full.into_body(), 10).await.unwrap(), "0123456789");
    assert_eq!(slots.available_permits(), 1);

    let head = respond_with_object(
        &storage,
        &Arc::new(Semaphore::new(0)),
        &object,
        &HeaderMap::new(),
        Method::HEAD,
        cache_headers(&object, CACHE_CONTROL_IMMUTABLE).unwrap(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(head.status(), StatusCode::OK);
    assert_eq!(head.headers()[CACHE_CONTROL], CACHE_CONTROL_IMMUTABLE);
    assert_eq!(head.headers()[CONTENT_LENGTH], "10");
    assert!(to_bytes(head.into_body(), 10).await.unwrap().is_empty());
}

#[tokio::test]
async fn matching_if_none_match_returns_304_without_read_slot() {
    let (response, slots, etag) = conditional_get(
        &[(IF_NONE_MATCH, "\"stale\", W/{etag}")],
        0,
        CACHE_CONTROL_IMMUTABLE,
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(response.headers()[ETAG], etag.as_str());
    assert_eq!(response.headers()[CACHE_CONTROL], CACHE_CONTROL_IMMUTABLE);
    assert_eq!(slots.available_permits(), 0);
}

#[tokio::test]
async fn if_range_applies_only_for_strong_matching_etag() {
    let (partial, _, _) = conditional_get(
        &[(RANGE, "bytes=3-6"), (IF_RANGE, "{etag}")],
        1,
        CACHE_CONTROL_IMMUTABLE,
    )
    .await;
    assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(to_bytes(partial.into_body(), 4).await.unwrap(), "3456");

    let (full, _, _) = conditional_get(
        &[(RANGE, "bytes=3-6"), (IF_RANGE, "W/{etag}")],
        1,
        CACHE_CONTROL_IMMUTABLE,
    )
    .await;
    assert_eq!(full.status(), StatusCode::OK);
    assert!(full.headers().get(CONTENT_RANGE).is_none());
    assert_eq!(to_bytes(full.into_body(), 10).await.unwrap(), "0123456789");
}
