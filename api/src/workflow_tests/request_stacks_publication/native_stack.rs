use super::*;
use crate::workflow_tests::native_vcs::{Native, native, owner};
use scope_vcs::NativeRequestRevisionResponse;

pub(super) struct NativeStackFixture {
    pub(super) native: Native,
    pub(super) state: AppState,
    pub(super) parent_id: String,
    pub(super) child_id: String,
    pub(super) parent_pin: String,
    pub(super) child_head: String,
}

impl NativeStackFixture {
    pub(super) async fn create() -> Self {
        let native = native().await;
        native.seed_main().await;
        let state = native.state.clone();
        let parent_id = start_private_request(&state, "stack-parent", None).await;
        let parent = revise(&native, &parent_id, &[("/parent.txt", b"parent layer\n")]).await;
        submit_private_request(&state, &parent_id).await;
        let base = serde_json::json!({
            "kind": "request", "request_id": parent_id,
            "revision_id": parent.revision_id, "head_oid": parent.head_oid,
        });
        let child_id = start_private_request(&state, "stack-child", Some(base)).await;
        let child = revise(&native, &child_id, &[("/child.txt", b"child layer\n")]).await;
        submit_private_request(&state, &child_id).await;
        state.check_refreshes.settled().await;
        Self {
            native,
            state,
            parent_id,
            child_id,
            parent_pin: parent.head_oid,
            child_head: child.head_oid,
        }
    }

    pub(super) async fn revise(
        &self,
        request_id: &str,
        files: &[(&str, &[u8])],
    ) -> NativeRequestRevisionResponse {
        revise(&self.native, request_id, files).await
    }

    pub(super) async fn extend_parent(&self) -> String {
        let files: [(&str, &[u8]); 2] = [
            ("/parent.txt", b"parent layer\n"),
            ("/parent-fixup.txt", b"parent extension\n"),
        ];
        self.revise(&self.parent_id, &files).await.head_oid
    }

    pub(super) async fn latest_child_revision(&self) -> RequestRevision {
        self.state
            .metadata
            .requests()
            .latest_request_revision(&self.child_id)
            .await
            .unwrap()
            .unwrap()
    }

    pub(super) async fn main_file(&self, path: &str) -> Option<String> {
        self.native
            .main_file(path)
            .await
            .map(|bytes| String::from_utf8(bytes).unwrap())
    }
}

async fn revise(
    native: &Native,
    request_id: &str,
    files: &[(&str, &[u8])],
) -> NativeRequestRevisionResponse {
    native
        .revise_files(("private", &owner()), request_id, files)
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_stack_extension_lands_parent_then_child_without_rewriting_child_review() {
    let fixture = NativeStackFixture::create().await;
    let state = &fixture.state;
    let original_revision = fixture.latest_child_revision().await;
    assert_child_layer(state, &fixture.child_id, &fixture.parent_pin).await;
    let blocked = merge_stack_request(state, &fixture.child_id, &fixture.child_head).await;
    assert_eq!(blocked.status(), StatusCode::CONFLICT);
    let parent_extension = fixture.extend_parent().await;
    let extended_child = stack_request(state, &fixture.child_id).await;
    assert_eq!(
        extended_child.change().unwrap().stack_status,
        RequestStackStatus::ParentExtended
    );
    assert_eq!(fixture.latest_child_revision().await, original_revision);
    assert_child_layer(state, &fixture.child_id, &fixture.parent_pin).await;
    let parent_merged = merge_stack_request(state, &fixture.parent_id, &parent_extension).await;
    assert_eq!(parent_merged.status(), StatusCode::OK);
    let retargeted = stack_request(state, &fixture.child_id).await;
    assert_eq!(retargeted.change().unwrap().head_oid, fixture.child_head);
    assert_eq!(
        retargeted.change().unwrap().base,
        RequestBase::Main {
            review_base_oid: fixture.parent_pin.clone()
        }
    );
    assert_eq!(fixture.latest_child_revision().await, original_revision);
    assert_child_layer(state, &fixture.child_id, &fixture.parent_pin).await;
    let child_merged = merge_stack_request(state, &fixture.child_id, &fixture.child_head).await;
    assert_eq!(child_merged.status(), StatusCode::OK);
    for (path, contents) in [
        ("/parent.txt", "parent layer\n"),
        ("/parent-fixup.txt", "parent extension\n"),
        ("/child.txt", "child layer\n"),
    ] {
        assert_eq!(fixture.main_file(path).await.as_deref(), Some(contents));
    }
}
