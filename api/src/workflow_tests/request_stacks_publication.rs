use super::*;
use scope_domain::requests::{
    Request as StackRequest, RequestBase, RequestRevision, RequestStackStatus,
};

use super::requests::start_private_request;

mod auto_merge;
mod native_stack;
mod navigation;
mod reparent;

use native_stack::NativeStackFixture;

async fn stack_request(state: &AppState, request_id: &str) -> StackRequest {
    state
        .metadata
        .requests()
        .request_by_id(request_id)
        .await
        .unwrap()
        .unwrap()
}

async fn submit_private_request(state: &AppState, request_id: &str) {
    let response = api_request(
        router(state.clone()),
        "POST",
        &format!("/v1/repos/owner/repo/requests/{request_id}/submit"),
        Some(&bearer_header()),
        Some("{}"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
}

async fn assert_child_layer(state: &AppState, child_id: &str, expected_base: &str) {
    let response = api_request(
        router(state.clone()),
        "GET",
        &format!("/v1/repos/owner/repo/requests/{child_id}/changes"),
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let changes = response_json(response).await;
    let comparison = &changes["comparison"];
    assert_eq!(comparison["base_oid"], expected_base);
    let paths = comparison["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(paths, ["child.txt"]);
}

async fn merge_stack_request(state: &AppState, request_id: &str, head: &str) -> Response {
    let body = serde_json::json!({ "expected_head_oid": head });
    api_request(
        router(state.clone()),
        "POST",
        &format!("/v1/repos/owner/repo/requests/{request_id}/merge"),
        Some(&bearer_header()),
        Some(&body.to_string()),
    )
    .await
}
