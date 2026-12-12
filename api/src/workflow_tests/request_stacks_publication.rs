use super::*;
use scope_domain::requests::{
    Request as StackRequest, RequestBase, RequestRevision, RequestStackStatus,
};

use super::requests::start_private_request;

mod auto_merge;
mod native_stack;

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

async fn assert_child_layer(state: &AppState, child_id: &str, expected_base: &str) {
    let changes = state
        .get(
            format!("/v1/repos/owner/repo/requests/{child_id}/changes"),
            &bearer_header(),
        )
        .ok()
        .await;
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

async fn merge_stack_request(state: &AppState, request_id: &str, head: &str, expected: StatusCode) {
    state
        .post(
            format!("/v1/repos/owner/repo/requests/{request_id}/merge"),
            &bearer_header(),
            serde_json::json!({ "expected_head_oid": head }),
        )
        .expect_status(expected)
        .await;
}
