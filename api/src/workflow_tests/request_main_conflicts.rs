use super::github_checks::{REQUEST_FILE, checks, contributor, contributor_request};
use super::native_vcs::{Native, native, owner};
use super::*;
use crate::http::request_state::MainChecks;
use scope_api_contract::RepoChangeKind;
use scope_api_contract::routes::repo_request_auto_merge;
use std::time::Duration;

const REQUESTS: &str = "/v1/repos/owner/repo/requests";
const QUEUE: &str = "/v1/repos/owner/repo/requests/queue?section=active";

struct Conflicted {
    native: Native,
    request_id: String,
    head: String,
}

async fn conflicted() -> Conflicted {
    let native = native().await;
    native.seed_main().await;
    let bearer = owner();
    let request_id = native
        .start_request_id(&bearer, "conflicted", "private")
        .await;
    let files: [(&str, &[u8]); 2] = [
        ("/README.md", b"one\nrequest\nthree\n"),
        ("/untouched.txt", b"only in the request\n"),
    ];
    let head = native
        .revise_files(("private", &bearer), &request_id, &files)
        .await
        .head_oid;
    native.submit(&bearer, &request_id).await;
    native.state.check_refreshes.settled().await;
    let before = checks(&native.state, &request_id, &bearer).await;
    assert_eq!(before["mergeability"]["status"], "Ready");
    assert!(before["mergeability"]["conflicts"].is_null());
    native
        .push_files("private", &bearer, &[("/README.md", b"one\nmain\nthree\n")])
        .await;
    Conflicted {
        native,
        request_id,
        head,
    }
}

impl Conflicted {
    async fn mergeability_everywhere(&self, state: &AppState) -> [serde_json::Value; 3] {
        let own = |rows: &serde_json::Value, id: &str| {
            let rows = rows["requests"].as_array().unwrap();
            let row = rows
                .iter()
                .find(|row| row.pointer(id).unwrap() == &*self.request_id);
            row.unwrap().clone()
        };
        let list = state.get(REQUESTS, &owner()).ok().await;
        let queue = state.get(QUEUE, &owner()).ok().await;
        [
            checks(state, &self.request_id, &owner()).await["mergeability"].clone(),
            own(&list, "/id")["mergeability"].clone(),
            own(&queue, "/request/id")["request"]["mergeability"].clone(),
        ]
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_still_on_its_first_base_names_its_conflicts_until_a_revision_resolves_them() {
    let fixture = conflicted().await;
    let state = &fixture.native.state;
    for mergeability in fixture.mergeability_everywhere(state).await {
        assert_eq!(mergeability["status"], "IntegrationConflict");
        assert_eq!(
            mergeability["conflicts"],
            serde_json::json!({"paths": ["/README.md"], "total": 1})
        );
    }

    let route = repo_request_auto_merge(TEST_REPO_OWNER, TEST_REPO_NAME, &fixture.request_id);
    let auto_merge = state.get(route.clone(), &owner()).ok().await;
    assert_eq!(auto_merge["can_enable"], false);
    state
        .post(
            route,
            &owner(),
            serde_json::json!({
                "expected_revision_id": auto_merge["revision_id"],
                "expected_head_oid": fixture.head,
            }),
        )
        .expect_status(StatusCode::CONFLICT)
        .await;

    fixture
        .native
        .revise_files(
            ("private", &owner()),
            &fixture.request_id,
            &[("/README.md", b"one\nmain and request\nthree\n")],
        )
        .await;
    state.check_refreshes.settled().await;
    let resolved = checks(state, &fixture.request_id, &owner()).await;
    assert_eq!(resolved["mergeability"]["status"], "Ready");
    assert!(resolved["mergeability"]["conflicts"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unfinished_check_claims_neither_outcome_and_readers_hear_when_it_finishes() {
    let fixture = conflicted().await;
    let mut slow = fixture.native.state.replica_for_tests();
    slow.main_checks = Arc::new(MainChecks::waiting(Duration::ZERO));
    let mut events = slow.repo_events.subscribe(TEST_REPO_ID);

    let mut failing = slow.clone();
    failing.main_checks = Arc::default();
    failing.runtime_budgets = Arc::new(crate::runtime_budgets::RuntimeBudgets::from_env().unwrap());
    failing.runtime_budgets.close_native_reads();
    for unfinished in [&failing, &slow] {
        let list = unfinished.get(REQUESTS, &owner()).ok().await;
        let mergeability = &list["requests"][0]["mergeability"];
        assert_eq!(mergeability["status"], "ConflictsNotChecked");
        assert!(mergeability["conflicts"].is_null());
    }

    let finished = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let event = events.recv().await.unwrap().event;
            if let RepoChangeKind::RepositoryChanged { reason, .. } = event.kind
                && reason == "request-stack-updated"
            {
                return;
            }
        }
    });
    finished.await.unwrap();
    for mergeability in fixture.mergeability_everywhere(&slow).await {
        assert_eq!(mergeability["status"], "IntegrationConflict");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conflict_stops_auto_merge_before_ci_finishes_and_reaches_the_contributor() {
    let request = contributor_request(&["ci / test"]).await;
    let (state, id) = (&request.state, &request.request_id);
    let route = repo_request_auto_merge(TEST_REPO_OWNER, TEST_REPO_NAME, id);
    let ready = state.get(route.clone(), &owner()).ok().await;
    let body = serde_json::json!({
        "expected_revision_id": ready["revision_id"],
        "expected_head_oid": request.head(),
    });
    let active = state.post(route.clone(), &owner(), body).ok().await;
    assert_eq!(active["intent"]["status"], "Active");

    let main: [(&str, &[u8]); 2] = [
        (REQUEST_FILE, b"main\n"),
        ("/secret/plan.txt", b"private\n"),
    ];
    request.native.push_files("private", &owner(), &main).await;
    let seen = checks(state, id, &contributor()).await;
    assert_eq!(seen["mergeability"]["status"], "IntegrationConflict");
    assert_eq!(
        seen["mergeability"]["conflicts"],
        serde_json::json!({"paths": [REQUEST_FILE], "total": 1})
    );

    crate::use_cases::request_auto_merge::reconcile_once(state, unix_now())
        .await
        .unwrap();
    let stopped = state.get(route, &owner()).ok().await;
    assert_eq!(stopped["intent"]["status"], "Stopped");
    assert_eq!(stopped["intent"]["reason"], "MergeConflict");
}
