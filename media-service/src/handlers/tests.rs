use super::*;
use axum::body::to_bytes;
use bytes::Bytes;
use scope_media_storage::WriteAttempt;
use scope_storage::MemoryBackend;
use sha2::{Digest, Sha256};
use tokio_stream::wrappers::ReceiverStream;

async fn fixture() -> (scope_media_storage::MediaStorage, RequestMediaObject) {
    let storage = scope_media_storage::MediaStorage::encrypted(
        Arc::new(MemoryBackend::default()),
        [21; 32],
        1,
    )
    .unwrap();
    let attempt = WriteAttempt::new("att_test", "original", "upload_test").unwrap();
    let plaintext = b"0123456789".to_vec();
    let part = storage.plan_part(&attempt, 1, &plaintext).unwrap();
    storage.write_part(&part, plaintext.clone()).await.unwrap();
    let object = scope_media_storage::seal_parts(
        "video/mp4",
        plaintext.len() as u64,
        &hex::encode(Sha256::digest(&plaintext)),
        vec![part],
    )
    .unwrap();
    (storage, object)
}

#[tokio::test]
async fn full_and_partial_get_emit_exact_headers_and_bytes() {
    let (storage, object) = fixture().await;
    let slots = Arc::new(Semaphore::new(1));
    let permit = slots.clone().acquire_owned().await.unwrap();
    let response = media_response(
        &storage,
        &object,
        RequestedRange::Full,
        Method::GET,
        Some(permit),
        cache_headers(&object, 400, 100).unwrap(),
        Some("recording.mov"),
    )
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[ACCEPT_RANGES], "bytes");
    assert_eq!(response.headers()[CONTENT_LENGTH], "10");
    assert_eq!(response.headers()[CONTENT_TYPE], "video/mp4");
    assert_eq!(
        response.headers()[CACHE_CONTROL],
        "private, max-age=300, immutable"
    );
    assert_eq!(
        response.headers()[ETAG],
        format!("\"{}\"", object.sha256).as_str()
    );
    assert!(
        response.headers()[CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .starts_with("attachment; filename=\"recording.mov\"")
    );
    assert!(slots.try_acquire().is_err());
    let body = to_bytes(response.into_body(), 10).await.unwrap();
    assert_eq!(body, "0123456789");
    assert!(slots.try_acquire().is_ok());

    let permit = slots.clone().acquire_owned().await.unwrap();
    let response = media_response(
        &storage,
        &object,
        RequestedRange::Partial(3..=6),
        Method::GET,
        Some(permit),
        cache_headers(&object, 400, 100).unwrap(),
        None,
    )
    .unwrap();
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(response.headers()[CONTENT_RANGE], "bytes 3-6/10");
    assert_eq!(response.headers()[CONTENT_LENGTH], "4");
    assert_eq!(to_bytes(response.into_body(), 4).await.unwrap(), "3456");
}

#[tokio::test]
async fn range_head_has_get_headers_and_no_body() {
    let (storage, object) = fixture().await;
    let response = media_response(
        &storage,
        &object,
        RequestedRange::Partial(3..=6),
        Method::HEAD,
        None,
        cache_headers(&object, 400, 100).unwrap(),
        None,
    )
    .unwrap();
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(response.headers()[CONTENT_RANGE], "bytes 3-6/10");
    assert_eq!(response.headers()[CONTENT_LENGTH], "4");
    assert!(to_bytes(response.into_body(), 1).await.unwrap().is_empty());
}

#[tokio::test]
async fn cache_lifetime_never_outlives_the_grant() {
    let (_, object) = fixture().await;
    for (expires_at_unix, now_unix, expected) in [
        (160, 100, "private, max-age=60, immutable"),
        (101, 100, "private, max-age=1, immutable"),
        (100, 100, "private, no-store"),
        (90, 100, "private, no-store"),
    ] {
        let headers = cache_headers(&object, expires_at_unix, now_unix).unwrap();
        assert_eq!(headers[CACHE_CONTROL], expected);
    }
}

async fn conditional_get(
    if_none_match: &[&str],
    read_permits: usize,
) -> (Response, Arc<Semaphore>, String) {
    let (storage, object) = fixture().await;
    let read_slots = Arc::new(Semaphore::new(read_permits));
    let strong = format!("\"{}\"", object.sha256);
    let mut request_headers = HeaderMap::new();
    for value in if_none_match {
        let value = value.replace("{etag}", &strong);
        request_headers.append(IF_NONE_MATCH, HeaderValue::from_str(&value).unwrap());
    }
    let response = respond_with_object(
        &storage,
        &read_slots,
        &object,
        &request_headers,
        Method::GET,
        cache_headers(&object, 400, 100).unwrap(),
        None,
    )
    .await
    .unwrap_or_else(IntoResponse::into_response);
    (response, read_slots, strong)
}

#[tokio::test(start_paused = true)]
async fn a_matching_if_none_match_answers_not_modified_without_a_read_slot() {
    for if_none_match in [
        &["*"][..],
        &["{etag}"],
        &["W/{etag}"],
        &["\"stale\", W/{etag} , \"other\""],
        &["\"stale\"", "{etag}"],
    ] {
        let (response, read_slots, etag) = conditional_get(if_none_match, 0).await;
        assert_eq!(
            response.status(),
            StatusCode::NOT_MODIFIED,
            "{if_none_match:?}"
        );
        assert_eq!(response.headers()[ETAG], etag.as_str());
        assert_eq!(
            response.headers()[CACHE_CONTROL],
            "private, max-age=300, immutable"
        );
        assert_eq!(response.headers()[ACCEPT_RANGES], "bytes");
        assert!(response.headers().get(CONTENT_TYPE).is_none());
        assert_eq!(read_slots.available_permits(), 0);
        assert!(to_bytes(response.into_body(), 1).await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_mismatched_if_none_match_serves_the_object() {
    let (response, read_slots, _) =
        conditional_get(&["\"stale\", W/\"other\"", "\"{etag}-gzip\""], 1).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(read_slots.available_permits(), 0);
    assert_eq!(
        to_bytes(response.into_body(), 10).await.unwrap(),
        "0123456789"
    );
    assert_eq!(read_slots.available_permits(), 1);
}

#[tokio::test(start_paused = true)]
async fn admission_waits_for_a_slot_before_reporting_busy() {
    let slots = Arc::new(Semaphore::new(1));
    let held = slots.clone().acquire_owned().await.unwrap();
    let release = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        drop(held);
    });
    drop(admit(&slots, READ_ADMISSION_WAIT, "busy").await.unwrap());
    release.await.unwrap();

    let _held = slots.clone().acquire_owned().await.unwrap();
    let busy = admit(&slots, READ_ADMISSION_WAIT, "busy")
        .await
        .unwrap_err();
    assert_eq!(busy.status(), StatusCode::SERVICE_UNAVAILABLE);
}

fn streamed_body(frames: Vec<(u64, &'static [u8])>) -> axum::extract::Request {
    let (sender, receiver) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(1);
    tokio::spawn(async move {
        for (delay_secs, frame) in frames {
            tokio::time::sleep(Duration::from_secs(delay_secs)).await;
            if sender.send(Ok(Bytes::from_static(frame))).await.is_err() {
                return;
            }
        }
    });
    axum::extract::Request::new(Body::from_stream(ReceiverStream::new(receiver)))
}

#[tokio::test(start_paused = true)]
async fn upload_bodies_fail_on_stalls_not_on_slow_steady_progress() {
    let slow = buffer_upload_body(streamed_body(vec![(15, b"part"); 6]))
        .await
        .unwrap();
    assert_eq!(slow, b"part".repeat(6));

    let stalled = buffer_upload_body(streamed_body(vec![(0, b"part"), (3600, b"late")]))
        .await
        .unwrap_err();
    assert_eq!(stalled.status(), StatusCode::REQUEST_TIMEOUT);

    let endless = buffer_upload_body(streamed_body(vec![(15, b"x"); 100]))
        .await
        .unwrap_err();
    assert_eq!(endless.status(), StatusCode::REQUEST_TIMEOUT);

    let too_large = buffer_upload_body(axum::extract::Request::new(Body::from(vec![
        0_u8;
        MAX_CHUNK_BYTES
            + 1
    ])))
    .await
    .unwrap_err();
    assert_eq!(too_large.status(), StatusCode::PAYLOAD_TOO_LARGE);
}
