use super::{
    requests::{request_uri, revision},
    *,
};
use axum::body::Bytes;
use futures_util::stream;
use scope_vcs::{NativeRequestRevisionRequest, NativeRequestRevisionResponse};

fn full_revision(
    expected_head_oid: Option<&str>,
    files: &[(&str, &[u8])],
) -> NativeRequestRevisionRequest {
    let ops = files
        .iter()
        .map(|(path, bytes)| upsert(path, bytes))
        .collect();
    let uploads = files.iter().map(|(_, bytes)| upload(bytes)).collect();
    NativeRequestRevisionRequest {
        expected_head_oid: expected_head_oid.map(str::to_string),
        ..revision(ops, uploads)
    }
}

async fn head(native: &Native, request_id: &str) -> String {
    let request = native
        .json_ok("GET", &request_uri(request_id, ""), &owner(), None)
        .await;
    let head = &request["request"]["change"]["head_oid"];
    head.as_str().unwrap().to_string()
}

async fn push(
    native: &Native,
    request_id: &str,
    body: &NativeRequestRevisionRequest,
) -> NativeRequestRevisionResponse {
    native.revise("private", &owner(), request_id, body).await
}

async fn refused(native: &Native, request_id: &str, body: &NativeRequestRevisionRequest) {
    let (status, reply) = native
        .upload_revision("private", &owner(), request_id, body)
        .await;
    let reply = String::from_utf8_lossy(&reply);
    assert_eq!(status, StatusCode::CONFLICT, "{reply}");
}

async fn overtaken(
    native: &Native,
    request_id: &str,
    slower: &NativeRequestRevisionRequest,
    faster: &NativeRequestRevisionRequest,
) -> (StatusCode, Vec<u8>, NativeRequestRevisionResponse) {
    let (landed, landing) = tokio::sync::oneshot::channel();
    let (other, request, faster) = (native.clone(), request_id.to_string(), faster.clone());
    let bytes = serde_json::to_vec(slower).unwrap();
    let body = stream::once(async move {
        landed.send(push(&other, &request, &faster).await).unwrap();
        Ok::<_, std::io::Error>(Bytes::from(bytes))
    });
    let uri = routes::vcs_request_revisions("private", TEST_REPO_OWNER, TEST_REPO_NAME, request_id);
    let request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json")
        .header(AUTHORIZATION, owner())
        .body(Body::from_stream(body))
        .unwrap();
    let response = native.app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let reply = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, reply.to_vec(), landing.await.unwrap())
}

#[tokio::test]
async fn stale_native_pushes_keep_the_newer_revision_and_retries_return_the_stored_one() {
    let native = native().await;
    native.seed_main().await;
    let request_id = native
        .start_request_id(&owner(), "two-copies", "private")
        .await;
    let started = head(&native, &request_id).await;
    let mine: (&str, &[u8]) = ("/docs/mine.md", b"mine\n");
    let theirs: (&str, &[u8]) = ("/docs/theirs.md", b"theirs\n");

    let first_push = full_revision(Some(&started), &[mine]);
    let first = push(&native, &request_id, &first_push).await;
    let retry = NativeRequestRevisionRequest {
        message: String::new(),
        ..first_push
    };
    assert_eq!(push(&native, &request_id, &retry).await, first);

    let from_first = Some(first.head_oid.as_str());
    let second = push(&native, &request_id, &full_revision(from_first, &[theirs])).await;
    refused(&native, &request_id, &retry).await;
    let stale = full_revision(from_first, &[mine, ("/docs/more.md", b"more\n")]);
    refused(&native, &request_id, &stale).await;
    assert_eq!(head(&native, &request_id).await, second.head_oid);

    let merged = full_revision(Some(&second.head_oid), &[mine, theirs]);
    let merged = push(&native, &request_id, &merged).await;
    let changes = native.changes(&owner(), &request_id, "").await;
    assert_eq!(changes["revisions"].as_array().unwrap().len(), 3);
    let legacy = push(&native, &request_id, &full_revision(None, &[mine])).await;
    assert_ne!(legacy.head_oid, merged.head_oid);
}

#[tokio::test]
async fn native_pushes_overtaken_during_upload_never_replace_the_faster_revision() {
    let native = native().await;
    native.seed_main().await;
    let request_id = native
        .start_request_id(&owner(), "overtaken", "private")
        .await;
    let started = head(&native, &request_id).await;
    let first = full_revision(Some(&started), &[("/docs/a.md", b"first\n")]);
    let (status, reply, landed) = overtaken(&native, &request_id, &first, &first).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&reply)
    );
    let replayed: NativeRequestRevisionResponse = serde_json::from_slice(&reply).unwrap();
    assert_eq!(replayed, landed);

    let mut current = landed.head_oid;
    for (guarded, faster) in [(true, b"fast one\n"), (false, b"fast two\n")] {
        let slower = guarded.then_some(current.as_str());
        let slower = full_revision(slower, &[("/docs/a.md", b"slow\n")]);
        let faster = full_revision(Some(&current), &[("/docs/a.md", faster)]);
        let (status, _, landed) = overtaken(&native, &request_id, &slower, &faster).await;
        assert_eq!(status, StatusCode::CONFLICT, "guarded: {guarded}");
        assert_eq!(head(&native, &request_id).await, landed.head_oid);
        current = landed.head_oid;
    }
}
