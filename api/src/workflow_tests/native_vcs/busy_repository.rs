use super::*;
use crate::runtime_budgets::RuntimeBudgets;
use axum::body::Bytes;
use futures_util::{StreamExt as _, stream};

const OTHER_REPO: &str = "quiet";

fn unfinished_push(app: &axum::Router) -> (Arc<tokio::sync::Notify>, tokio::task::JoinHandle<()>) {
    let started = Arc::new(tokio::sync::Notify::new());
    let reading = started.clone();
    let body = stream::once(async move {
        reading.notify_one();
        Ok::<_, std::io::Error>(Bytes::from_static(b"{"))
    })
    .chain(stream::pending());
    let request = Request::builder()
        .method("POST")
        .uri(routes::vcs_apply(
            "private",
            TEST_REPO_OWNER,
            TEST_REPO_NAME,
        ))
        .header("content-type", "application/json")
        .header(AUTHORIZATION, owner())
        .body(Body::from_stream(body))
        .unwrap();
    let app = app.clone();
    let pushing = tokio::spawn(async move {
        drop(app.oneshot(request).await);
    });
    (started, pushing)
}

async fn push_to_quiet_repository(native: &Native) -> StatusCode {
    let ops = [upsert("/README.md", b"quiet\n")];
    let prepare = PrepareRequest {
        expected_zone_seqs: BTreeMap::new(),
        ops: ops.to_vec(),
        expected_incarnation_id: None,
    };
    let uri = routes::vcs_prepare("private", TEST_REPO_OWNER, OTHER_REPO);
    let body = serde_json::to_value(&prepare).unwrap();
    let ticket: PrepareResponse = native.app.post(uri, &owner(), body).ok_as().await;
    let apply = ApplyRequest {
        ticket_id: ticket.ticket_id,
        message: "quiet change".into(),
        ops: ops.to_vec(),
        uploaded_objects: vec![upload(b"quiet\n")],
    };
    let uri = routes::vcs_apply("private", TEST_REPO_OWNER, OTHER_REPO);
    let body = serde_json::to_value(&apply).unwrap();
    native.app.post(uri, &owner(), body).status().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_at_their_push_limit_waits_until_one_of_their_pushes_ends() {
    let mut native = native().await;
    native.state.runtime_budgets = Arc::new(RuntimeBudgets::with_one_push_per_person());
    let native = Native::of(native.state);
    let created = serde_json::json!({ "name": OTHER_REPO });
    native.app.post(routes::REPOS, &owner(), created).ok().await;

    let (started, first) = unfinished_push(&native.app);
    started.notified().await;
    let mut second = Box::pin(push_to_quiet_repository(&native));
    let half_a_second = std::time::Duration::from_millis(500);
    let answered = tokio::time::timeout(half_a_second, &mut second).await;
    assert!(answered.is_err(), "{answered:?}");
    first.abort();
    assert_eq!(second.await, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pushes_waiting_for_one_repository_leave_the_others_free() {
    let mut native = native().await;
    native.state.runtime_budgets = Arc::new(RuntimeBudgets::with_two_writers());
    let native = Native::of(native.state);
    let created = serde_json::json!({ "name": OTHER_REPO });
    native.app.post(routes::REPOS, &owner(), created).ok().await;

    let (started, first) = unfinished_push(&native.app);
    started.notified().await;
    let (_, second) = unfinished_push(&native.app);
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(push_to_quiet_repository(&native).await, StatusCode::OK);

    let files = [("/README.md", b"queued\n".as_slice())];
    let owner = owner();
    let queued = native.push_files("private", &owner, &files);
    let release = async {
        first.abort();
        second.abort();
    };
    tokio::join!(queued, release);
}
