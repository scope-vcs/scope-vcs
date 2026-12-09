use super::*;
use requests::request_uri;
use serde_json::{Value, json};

impl Native {
    async fn request_json(&self, request_id: &str) -> Value {
        let uri = request_uri(request_id, "");
        self.json_ok("GET", &uri, &owner(), None).await["request"].clone()
    }

    async fn stacked_child(&self, view: &str, extended: bool) -> (String, String, String) {
        let owner = owner();
        let parent_id = self.start_request_id(&owner, "lineage-parent", view).await;
        let target = (view, owner.as_str());
        let parent = self
            .revise_files(target, &parent_id, &[("/docs/parent.md", b"parent\n")])
            .await;
        self.submit(&owner, &parent_id).await;
        let base = json!({
            "kind": "request",
            "request_id": parent_id,
            "revision_id": parent.revision_id,
            "head_oid": parent.head_oid,
        });
        let body = json!({"name": "lineage-child", "view": view, "base": base});
        let child_id = self.start_with(&owner, body).await;
        self.revise_files(target, &child_id, &[("/docs/child.md", b"child\n")])
            .await;
        self.submit(&owner, &child_id).await;
        let child = self.request_json(&child_id).await;
        assert_eq!(child["change"]["stack_status"], "waiting_for_parent");
        if extended {
            self.revise_files(target, &parent_id, &[("/docs/parent.md", b"parent v2\n")])
                .await;
            let child = self.request_json(&child_id).await;
            assert_eq!(child["change"]["stack_status"], "parent_extended");
            assert_eq!(child["change"]["base"]["revision_id"], parent.revision_id);
        }
        (parent_id, child_id, parent.head_oid)
    }
}

async fn retargeted(view: &str, extended: bool) -> (Native, Value) {
    let native = native().await;
    native.seed_main().await;
    let (parent_id, child_id, pinned_head) = native.stacked_child(view, extended).await;
    let (status, merged) = native.merge_request(&parent_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    let child = native.request_json(&child_id).await;
    assert_eq!(child["change"]["base"]["kind"], "main");
    assert_eq!(child["change"]["base"]["review_base_oid"], pinned_head);
    assert_eq!(child["change"]["stack_depth"], 1);
    let changes = native.changes(&owner(), &child_id, "").await;
    assert_eq!(requests::changed_paths(&changes), ["docs/child.md"]);
    (native, child)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parent_edits_of_the_same_file_extend_rather_than_rewrite_the_child_pin() {
    let (_, child) = retargeted("private", true).await;
    assert_eq!(child["change"]["stack_status"], "main");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_exact_public_pin_retargets_onto_the_landed_view_main() {
    let (native, child) = retargeted("public", false).await;
    assert_eq!(child["change"]["stack_status"], "main");
    let uri = request_uri(child["id"].as_str().unwrap(), "");
    let public = native.json_ok("GET", &uri, &member(), None).await;
    assert_eq!(
        child["change"]["main_ancestor_oid"],
        public["request"]["mergeability"]["current_main_oid"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_extended_public_pin_needs_a_main_update_after_the_parent_lands() {
    let (_, child) = retargeted("public", true).await;
    assert_eq!(child["change"]["stack_status"], "needs_main_update");
    assert_eq!(child["mergeability"]["status"], "NeedsMainUpdate");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn child_uploads_that_omit_the_parent_revision_keep_their_pin() {
    let native = native().await;
    native.seed_main().await;
    let (_, child_id, _) = native.stacked_child("private", true).await;
    let pinned = native.request_json(&child_id).await["change"]["base"].clone();
    let target = ("private", owner());
    native
        .revise_files(
            (target.0, &target.1),
            &child_id,
            &[("/docs/child.md", b"child v2\n")],
        )
        .await;
    let child = native.request_json(&child_id).await;
    assert_eq!(child["change"]["base"], pinned);
    assert_eq!(child["change"]["base_version"], 1);
}
