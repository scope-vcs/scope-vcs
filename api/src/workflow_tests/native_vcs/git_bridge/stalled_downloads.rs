use super::*;
use crate::{git::upload::pkt_line, runtime_budgets::RuntimeBudgets};
use axum::response::Response;
use scope_api_contract::CAPACITY_EXHAUSTED_MESSAGE;
use std::time::Duration;

const ASSET_BYTES: usize = 1024 * 1024;

fn clone_request(tip: &str) -> Request<Body> {
    fetch_request(tip, None)
}

fn fetch_request(tip: &str, held: Option<&str>) -> Request<Body> {
    let mut body = pkt_line(b"command=fetch\n");
    body.extend(b"0001");
    body.extend(pkt_line(format!("want {tip}\n").as_bytes()));
    if let Some(held) = held {
        body.extend(pkt_line(format!("have {held}\n").as_bytes()));
    }
    body.extend(pkt_line(b"done\n"));
    body.extend(b"0000");
    Request::builder()
        .method("POST")
        .uri("/git/private/owner/repo/git-upload-pack")
        .header("Git-Protocol", "version=2")
        .header(AUTHORIZATION, owner())
        .body(Body::from(body))
        .unwrap()
}

fn objects_request(contents: &[u8]) -> Request<Body> {
    let body = serde_json::json!({ "object_ids": [blob_id(contents)] });
    Request::builder()
        .method("POST")
        .uri(routes::vcs_objects(
            "private",
            TEST_REPO_OWNER,
            TEST_REPO_NAME,
        ))
        .header("content-type", "application/json")
        .header(AUTHORIZATION, owner())
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn incompressible(bytes: usize, mut seed: u64) -> Vec<u8> {
    let next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as u8
    };
    std::iter::repeat_with(next).take(bytes).collect()
}

async fn read_to_end(response: Response) -> Vec<u8> {
    to_bytes(response.into_body(), 8 * ASSET_BYTES)
        .await
        .unwrap()
        .to_vec()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stalled_downloads_leave_file_views_and_git_to_everyone_else() {
    let mut native = native().await;
    native.state.runtime_budgets = Arc::new(RuntimeBudgets::with_one_reader());
    let bridge = ViewRepo::serve(Native::of(native.state)).await;
    let asset = incompressible(ASSET_BYTES, 1);
    let files = [("/README.md", b"hello\n".as_slice()), ("/asset", &asset)];
    bridge.native.push_files("private", &owner(), &files).await;
    let tip = bridge.remote_main("private", &owner()).await;
    let app = &bridge.native.app;
    let budgets = &bridge.native.state.runtime_budgets;

    let stalled_clone = app.clone().oneshot(clone_request(&tip)).await.unwrap();
    let stalled_objects = app.clone().oneshot(objects_request(&asset)).await.unwrap();
    let abandoned = app.clone().oneshot(clone_request(&tip)).await.unwrap();
    assert_eq!(stalled_objects.status(), StatusCode::OK);

    let uri = "/v1/repos/owner/repo/files/content?path=README.md";
    let viewed = app.get(uri, &owner()).ok().await;
    assert!(viewed.to_string().contains("hello"), "{viewed}");
    bridge.clone_ok("public", Some(&member()), "member").await;
    assert_eq!(
        bridge.read("member", "README.md").as_deref(),
        Some("hello\n")
    );
    let refused = app.clone().oneshot(clone_request(&tip)).await.unwrap();
    let refused = read_to_end(refused).await;
    let refused = String::from_utf8_lossy(&refused);
    assert!(refused.contains(CAPACITY_EXHAUSTED_MESSAGE), "{refused}");

    drop(abandoned);
    let packed = read_to_end(stalled_clone).await;
    assert!(packed.len() > ASSET_BYTES && packed.ends_with(b"0000"));
    let framed = read_to_end(stalled_objects).await;
    assert!(
        framed
            .windows(4096)
            .any(|part| part == &asset[ASSET_BYTES - 4096..])
    );
    let freed = async {
        while budgets.free_download_slots() < 8 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), freed)
        .await
        .expect("finished downloads kept their slots");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stalled_far_behind_pull_lets_the_next_one_start() {
    let bridge = ViewRepo::serve(native().await).await;
    let mut tips = Vec::new();
    for version in 1..=7 {
        let model = incompressible(700 * 1024, version);
        let files = [("/model", &model[..])];
        bridge.native.push_files("private", &owner(), &files).await;
        tips.push(bridge.remote_main("private", &owner()).await);
    }
    let pull = || {
        let request = fetch_request(&tips[6], Some(&tips[0]));
        bridge.native.app.clone().oneshot(request)
    };
    let stalled = pull().await.unwrap();
    let budgets = &bridge.native.state.runtime_budgets;
    let freed = async {
        while budgets.admit_long_history(TEST_REPO_ID).await.is_err() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), freed)
        .await
        .expect("an unread pull kept the repository's place");
    let second = read_to_end(pull().await.unwrap()).await;
    let first = read_to_end(stalled).await;
    for pulled in [&first, &second] {
        assert!(pulled.len() > 4 * ASSET_BYTES && pulled.ends_with(b"0000"));
    }
}
