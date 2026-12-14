use super::*;
use crate::workflow_tests::github_checks::checks;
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
        let parent_id = native
            .start_request_id(&owner(), "stack-parent", "private")
            .await;
        let parent = revise(&native, &parent_id, &[("/parent.txt", b"parent layer\n")]).await;
        native.submit(&owner(), &parent_id).await;
        let child_id = native
            .start_stacked(&parent_id, &parent, "stack-child")
            .await;
        let child = revise(&native, &child_id, &[("/child.txt", b"child layer\n")]).await;
        native.submit(&owner(), &child_id).await;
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

async fn conflicted_child() -> (NativeStackFixture, String) {
    let fixture = NativeStackFixture::create().await;
    let state = &fixture.state;
    let child = fixture
        .revise(&fixture.child_id, &[("/README.md", b"one\nchild\nthree\n")])
        .await;
    state.check_refreshes.settled().await;
    fixture
        .native
        .push_files(
            "private",
            &owner(),
            &[("/README.md", b"one\nmain\nthree\n")],
        )
        .await;
    merge_stack_request(
        state,
        &fixture.parent_id,
        &fixture.parent_pin,
        StatusCode::OK,
    )
    .await;

    (fixture, child.head_oid)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_check_reset_does_not_skip_a_pending_probe_or_override_a_later_edit() {
    use crate::http::request_state::Retarget;

    let (fixture, _) = conflicted_child().await;
    let state = &fixture.state;
    let requests = state.metadata.requests();
    let snapshot = requests
        .request_state_snapshot(
            TEST_REPO_OWNER,
            TEST_REPO_NAME,
            &fixture.child_id,
            Some(&test_owner_id()),
        )
        .await
        .unwrap();
    let child = Retarget::for_snapshot(&snapshot).unwrap();
    requests
        .forget_request_check_evaluation(&fixture.child_id, &snapshot.evaluation.unwrap().id)
        .await
        .unwrap();
    let statuses = Retarget::statuses(
        state,
        &snapshot.repository,
        snapshot.current_main_oid.as_deref(),
        vec![child],
    )
    .await;
    assert_eq!(
        statuses[&fixture.child_id],
        RequestStackStatus::IntegrationConflict
    );

    let edited = state
        .patch(
            format!("/v1/repos/owner/repo/requests/{}", fixture.child_id),
            &owner(),
            serde_json::json!({"title": "Waiting for checks"}),
        )
        .ok()
        .await;
    assert_eq!(
        edited["request"]["mergeability"]["status"],
        "ChecksNotEvaluated"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_child_reports_a_content_conflict_when_its_parent_lands() {
    let (fixture, child_head) = conflicted_child().await;
    let state = &fixture.state;
    let linked = state
        .replica_for_tests()
        .post(
            format!("/v1/repos/owner/repo/requests/{}/links", fixture.parent_id),
            &owner(),
            serde_json::json!({"resolve": [fixture.child_id], "stop_resolving": []}),
        )
        .ok()
        .await;
    assert_eq!(
        linked["links"]["resolves"][0]["status"],
        "IntegrationConflict"
    );

    let mut busy = state.clone();
    busy.runtime_budgets =
        std::sync::Arc::new(crate::runtime_budgets::RuntimeBudgets::from_env().unwrap());
    busy.runtime_budgets.close_native_reads();
    let unavailable = checks(&busy, &fixture.child_id, &owner()).await;
    assert_eq!(unavailable["mergeability"]["status"], "NeedsMainUpdate");

    let edited = state
        .patch(
            format!("/v1/repos/owner/repo/requests/{}", fixture.child_id),
            &owner(),
            serde_json::json!({"title":"Child with a conflict"}),
        )
        .ok()
        .await;
    assert_eq!(
        edited["request"]["mergeability"]["status"],
        "IntegrationConflict"
    );

    let list = state
        .replica_for_tests()
        .get("/v1/repos/owner/repo/requests", &owner())
        .ok()
        .await;
    let child_row = list["requests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == fixture.child_id)
        .unwrap();
    assert_eq!(child_row["mergeability"]["status"], "IntegrationConflict");
    let queue = state
        .replica_for_tests()
        .get(
            "/v1/repos/owner/repo/requests/queue?section=active",
            &owner(),
        )
        .ok()
        .await;
    let queued = queue["requests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["request"]["id"] == fixture.child_id)
        .unwrap();
    assert_eq!(
        queued["request"]["mergeability"]["status"],
        "IntegrationConflict"
    );

    assert_eq!(queued["next_step"], "update");

    mutate_test_repo(state, Repository::bump_change_version).await;
    let ci = checks(&busy, &fixture.child_id, &owner()).await;
    assert_eq!(ci["mergeability"]["status"], "IntegrationConflict");
    assert_eq!(ci["mergeability"]["request_head_oid"], child_head);
    merge_stack_request(state, &fixture.child_id, &child_head, StatusCode::CONFLICT).await;

    fixture
        .native
        .push_files("private", &owner(), &[("/README.md", b"one\ntwo\nthree\n")])
        .await;
    state.check_refreshes.settled().await;
    let refreshed = checks(state, &fixture.child_id, &owner()).await;
    assert_eq!(refreshed["mergeability"]["status"], "Ready");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_stack_extension_lands_parent_then_child_without_rewriting_child_review() {
    let fixture = NativeStackFixture::create().await;
    let state = &fixture.state;
    let original_revision = fixture.latest_child_revision().await;
    assert_child_layer(state, &fixture.child_id, &fixture.parent_pin).await;
    merge_stack_request(
        state,
        &fixture.child_id,
        &fixture.child_head,
        StatusCode::CONFLICT,
    )
    .await;
    let parent_extension = fixture.extend_parent().await;
    let extended_child = stack_request(state, &fixture.child_id).await;
    assert_eq!(
        extended_child.change().unwrap().stack_status,
        RequestStackStatus::ParentExtended
    );
    assert_eq!(fixture.latest_child_revision().await, original_revision);
    assert_child_layer(state, &fixture.child_id, &fixture.parent_pin).await;
    merge_stack_request(state, &fixture.parent_id, &parent_extension, StatusCode::OK).await;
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
    let ci = checks(state, &fixture.child_id, &owner()).await;
    assert_eq!(ci["mergeability"]["status"], "Ready");
    fixture
        .native
        .set_rules(&[("/secret/**", "private"), ("/unused/**", "private")])
        .await;
    let unaffected = checks(state, &fixture.child_id, &owner()).await;
    assert_eq!(unaffected["mergeability"]["status"], "Ready");
    merge_stack_request(
        state,
        &fixture.child_id,
        &fixture.child_head,
        StatusCode::OK,
    )
    .await;
    for (path, contents) in [
        ("/parent.txt", "parent layer\n"),
        ("/parent-fixup.txt", "parent extension\n"),
        ("/child.txt", "child layer\n"),
    ] {
        assert_eq!(fixture.main_file(path).await.as_deref(), Some(contents));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changing_the_child_zone_or_rebuilding_its_history_blocks_a_retargeted_merge() {
    let fixture = NativeStackFixture::create().await;
    let state = &fixture.state;
    merge_stack_request(
        state,
        &fixture.parent_id,
        &fixture.parent_pin,
        StatusCode::OK,
    )
    .await;
    fixture
        .native
        .set_rules(&[("/secret/**", "private"), ("/child.txt", "private")])
        .await;
    let changed = checks(state, &fixture.child_id, &owner()).await;
    assert_eq!(changed["mergeability"]["status"], "NeedsMainUpdate");
    fixture
        .native
        .set_rules(&[("/secret/**", "private"), ("/parent.txt", "private")])
        .await;
    let rebuild = checks(state, &fixture.child_id, &owner()).await;
    assert_eq!(rebuild["mergeability"]["status"], "NeedsMainUpdate");
    merge_stack_request(
        state,
        &fixture.child_id,
        &fixture.child_head,
        StatusCode::CONFLICT,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changing_the_parent_zone_keeps_an_unaffected_child_mergeable() {
    let fixture = NativeStackFixture::create().await;
    let state = &fixture.state;
    let child = fixture
        .revise(
            &fixture.child_id,
            &[("/secret/child.txt", b"private child\n")],
        )
        .await;
    state.check_refreshes.settled().await;
    merge_stack_request(
        state,
        &fixture.parent_id,
        &fixture.parent_pin,
        StatusCode::OK,
    )
    .await;
    fixture
        .native
        .set_rules(&[("/secret/**", "private"), ("/parent.txt", "private")])
        .await;
    let ci = checks(state, &fixture.child_id, &owner()).await;
    assert_eq!(ci["mergeability"]["status"], "Ready");
    merge_stack_request(state, &fixture.child_id, &child.head_oid, StatusCode::OK).await;
    assert_eq!(
        fixture.main_file("/secret/child.txt").await.as_deref(),
        Some("private child\n")
    );
}
