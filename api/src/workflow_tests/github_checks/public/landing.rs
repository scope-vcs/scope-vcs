use super::*;
use scope_domain::requests::{
    RequestBase, RequestCheckEvaluation, RequestRevision, RequestStackStatus,
};

struct PublicStack {
    parent: OwnerRequest,
    parent_head: String,
    child_id: String,
    child_head: String,
}

impl PublicStack {
    async fn create() -> Self {
        let parent = approved_contribution("/parent.txt", "parent layer\n").await;
        assert_eq!(push_pass(&parent.state, unix_now()).await, 1);
        let parent_head = parent.head();
        let child_id = start_child(&parent, "landing-child").await;
        let child_head = parent
            .native
            .revise_files(
                ("public", &contributor()),
                &child_id,
                &[("/child.txt", b"child layer\n")],
            )
            .await
            .head_oid;
        parent.native.submit(&contributor(), &child_id).await;
        parent.settle().await;
        Self {
            parent,
            parent_head,
            child_id,
            child_head,
        }
    }

    fn state(&self) -> &AppState {
        &self.parent.state
    }

    async fn revision(&self) -> RequestRevision {
        self.state()
            .metadata
            .requests()
            .latest_request_revision(&self.child_id)
            .await
            .unwrap()
            .unwrap()
    }

    async fn evaluation(&self, request_id: &str, head: &str) -> RequestCheckEvaluation {
        self.parent.settle().await;
        self.state()
            .metadata
            .requests()
            .request_check_evaluation(request_id, head)
            .await
            .unwrap()
            .unwrap()
    }

    async fn green(&self, tested: &str, run_id: u64) {
        self.parent.fake.report_check_runs(
            tested,
            vec![check_run(run_id, REQUIRED_CHECK, tested, Some("success"))],
        );
        deliver_check_run(self.state(), GITHUB_REPOSITORY_ID, tested).await;
    }

    async fn view_main(&self) -> String {
        let uri = scope_api_contract::routes::repo_request(
            TEST_REPO_OWNER,
            TEST_REPO_NAME,
            &self.child_id,
        );
        let request = self
            .parent
            .native
            .json_ok("GET", &uri, &contributor(), None)
            .await;
        request["request"]["mergeability"]["current_main_oid"]
            .as_str()
            .unwrap()
            .to_string()
    }

    async fn comparison(&self, revision: Option<&str>) -> serde_json::Value {
        let query = revision
            .map(|id| format!("?revision={id}"))
            .unwrap_or_default();
        let changes = self
            .parent
            .native
            .changes(&contributor(), &self.child_id, &query)
            .await;
        changes["comparison"].clone()
    }

    async fn approve_child(&self) {
        let head = stored_request(self.state(), &self.child_id)
            .await
            .change()
            .unwrap()
            .head_oid
            .clone();
        expect_json(
            api_request(
                router(self.state().clone()),
                "POST",
                &repo_request_checks_approve(TEST_REPO_OWNER, TEST_REPO_NAME, &self.child_id),
                Some(&reader()),
                Some(&serde_json::json!({ "expected_head_oid": head }).to_string()),
            )
            .await,
            StatusCode::OK,
        )
        .await;
    }

    async fn auto_merge(&self, body: Option<serde_json::Value>) -> serde_json::Value {
        let path = scope_api_contract::routes::repo_request_auto_merge(
            TEST_REPO_OWNER,
            TEST_REPO_NAME,
            &self.child_id,
        );
        let method = if body.is_some() { "POST" } else { "GET" };
        self.parent
            .native
            .json_ok(method, &path, &reader(), body)
            .await
    }
}

async fn start_child(parent: &OwnerRequest, name: &str) -> String {
    let revision = parent
        .state
        .metadata
        .requests()
        .latest_request_revision(&parent.request_id)
        .await
        .unwrap()
        .unwrap();
    let base = serde_json::json!({
        "kind": "request", "request_id": parent.request_id,
        "revision_id": revision.id, "head_oid": parent.head(),
    });
    parent
        .native
        .start_with(
            &contributor(),
            serde_json::json!({"name": name, "view": "public", "base": base}),
        )
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exact_public_parent_landing_preserves_child_review_and_worker_renews_approved_checks() {
    let fixture = PublicStack::create().await;
    let (state, fake) = (fixture.state(), &fixture.parent.fake);
    let original = fixture.revision().await;
    assert!(
        stored_request(state, &fixture.child_id)
            .await
            .change()
            .unwrap()
            .pushed_at_unix
            .is_some()
    );
    let comparison = fixture.comparison(None).await;
    assert_eq!(comparison["base_oid"], fixture.parent_head);
    assert_eq!(
        comparison["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| file["path"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["child.txt"]
    );
    let member = reader();
    assert_eq!(
        checks(state, &fixture.child_id, &member).await["state"],
        "awaiting-approval"
    );
    assert_eq!(push_pass(state, unix_now()).await, 0);
    let child_branch = format!("scope/requests/{}", fixture.child_id);
    assert_eq!(fake.branch_head(&child_branch), None);
    fixture.approve_child().await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    let old = fixture
        .evaluation(&fixture.child_id, &fixture.child_head)
        .await;
    for (path, contents) in [
        ("parent.txt", "parent layer\n".to_string()),
        ("child.txt", "child layer\n".to_string()),
        (PRIVATE_FILE, private_content()),
    ] {
        assert_eq!(file_at(fake, &old.tested_oid, path), contents);
    }
    let parent = fixture
        .evaluation(&fixture.parent.request_id, &fixture.parent_head)
        .await;
    fixture.green(&old.tested_oid, 1).await;
    let enabled = fixture
        .auto_merge(Some(serde_json::json!({
            "expected_revision_id": original.id,
            "expected_head_oid": fixture.child_head,
        })))
        .await;
    assert_eq!(enabled["intent"]["status"], "Active");
    assert_eq!(
        enabled["waiting_reason"],
        "Waiting for the parent request to land"
    );
    assert_eq!(
        merge(state, &fixture.child_id).await.status(),
        StatusCode::CONFLICT
    );
    fixture.green(&parent.tested_oid, 2).await;
    expect_json(fixture.parent.merge().await, StatusCode::OK).await;
    let view_main = fixture.view_main().await;
    let child = stored_request(state, &fixture.child_id).await;
    assert_eq!(child.change().unwrap().head_oid, fixture.child_head);
    assert_eq!(
        child.change().unwrap().base,
        RequestBase::Main {
            review_base_oid: fixture.parent_head.clone()
        }
    );
    assert_eq!(child.change().unwrap().main_ancestor_oid, view_main);
    assert_eq!(
        child.change().unwrap().stack_status,
        RequestStackStatus::Main
    );
    assert_eq!(fixture.revision().await, original);
    assert_eq!(fixture.comparison(None).await, comparison);
    let mut cursor = Default::default();
    crate::use_cases::request_checks::reconcile_request_checks_once(state, &mut cursor)
        .await
        .unwrap();
    let renewed = fixture
        .evaluation(&fixture.child_id, &fixture.child_head)
        .await;
    assert_ne!(renewed.tested_oid, old.tested_oid);
    assert_eq!(renewed.revision_id, original.id);
    assert_eq!(
        renewed.state,
        scope_domain::requests::RequestCheckEvaluationState::Started
    );
    fixture.green(&old.tested_oid, 3).await;
    assert_eq!(
        merge(state, &fixture.child_id).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        checks(state, &fixture.child_id, &member).await["mergeability"]["status"],
        "ChecksPending"
    );
    assert!(push_pass(state, unix_now()).await >= 1);
    assert_eq!(
        fake.branch_head(&child_branch),
        Some(renewed.tested_oid.clone())
    );
    let pending = fixture.auto_merge(None).await;
    assert_eq!(pending["intent"]["id"], enabled["intent"]["id"]);
    assert_eq!(pending["intent"]["status"], "Active");
    fixture.green(&renewed.tested_oid, 4).await;
    assert_eq!(
        crate::use_cases::request_auto_merge::reconcile_once(state, unix_now())
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        stored_request(state, &fixture.child_id).await.state(),
        scope_domain::requests::RequestState::Merged
    );
    let fulfilled = fixture.auto_merge(None).await;
    assert_eq!(fulfilled["intent"]["id"], enabled["intent"]["id"]);
    assert_eq!(fulfilled["intent"]["status"], "Fulfilled");
    let native = &fixture.parent.native;
    assert_eq!(
        native.main_file("/parent.txt").await.as_deref(),
        Some(b"parent layer\n".as_slice())
    );
    assert_eq!(
        native.main_file("/child.txt").await.as_deref(),
        Some(b"child layer\n".as_slice())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn anonymous_readers_page_real_public_stack_children_without_losing_parent_context() {
    let fixture = PublicStack::create().await;
    let native = &fixture.parent.native;
    let parent_id = fixture.parent.request_id.as_str();
    let sibling_id = start_child(&fixture.parent, "landing-sibling").await;
    let sibling_head = native
        .revise_files(
            ("public", &contributor()),
            &sibling_id,
            &[("/child.txt", b"child layer\n")],
        )
        .await
        .head_oid;
    native.submit(&contributor(), &sibling_id).await;
    let anonymous = |uri: String| async move {
        let (status, body) = native.call("GET", &uri, None, None).await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()
    };
    let children = format!("/v1/repos/owner/repo/requests/{parent_id}/children?limit=1");
    let first = anonymous(children.clone()).await;
    assert_eq!(first["requests"].as_array().unwrap().len(), 1);
    let cursor = first["next_cursor"].as_str().unwrap();
    let second = anonymous(format!("{children}&cursor={cursor}")).await;
    assert_eq!(second["requests"].as_array().unwrap().len(), 1);
    assert!(second["next_cursor"].is_null());
    let ids = std::collections::BTreeSet::from([
        first["requests"][0]["id"].as_str().unwrap(),
        second["requests"][0]["id"].as_str().unwrap(),
    ]);
    assert_eq!(
        ids,
        std::collections::BTreeSet::from([fixture.child_id.as_str(), sibling_id.as_str()])
    );
    for page in [&first, &second] {
        let row = &page["requests"][0];
        let id = row["id"].as_str().unwrap();
        let head = if id == sibling_id {
            &sibling_head
        } else {
            &fixture.child_head
        };
        assert_eq!(row["head_oid"], *head);
        let detail = anonymous(format!("/v1/repos/owner/repo/requests/{id}")).await;
        assert_eq!(detail["stack_navigation"]["parent"]["kind"], "available");
        assert_eq!(
            detail["stack_navigation"]["parent"]["request"]["id"],
            parent_id
        );
        assert_eq!(
            detail["request"]["change"]["base"]["head_oid"],
            fixture.parent_head
        );
    }
}

mod restack;
