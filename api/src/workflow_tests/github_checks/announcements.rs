use super::*;
use crate::repo_events::{DeliveredRepoEvent, RepoChangeKind};
use tokio::sync::broadcast::Receiver;

fn heard(events: &mut Receiver<DeliveredRepoEvent>) -> Vec<RepoChangeKind> {
    std::iter::from_fn(|| events.try_recv().ok())
        .map(|delivered| delivered.event.kind)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ci_is_announced_when_a_request_shows_the_change_even_if_announcing_it_first_fails() {
    let request = owner_request(&[REQUIRED_CHECK]).await;
    let state = &request.state;
    push_pass(state, unix_now()).await;
    let mut events = state.repo_events.subscribe(TEST_REPO_ID);
    let changed = || RepoChangeKind::RequestStateChanged {
        request_id: request.request_id.clone(),
        view: view("private").into(),
    };
    let done = Some("success");

    for (step, runs, announced) in [
        ("no runs yet", &[][..], true),
        ("the first run starts", &[(1, "lint", None)], true),
        (
            "optional runs move on",
            &[(1, "lint", done), (2, "docs", None)],
            false,
        ),
        (
            "the required run starts",
            &[(1, "lint", done), (3, REQUIRED_CHECK, None)],
            true,
        ),
        (
            "the same runs again",
            &[(1, "lint", done), (3, REQUIRED_CHECK, None)],
            false,
        ),
        (
            "the required run passes",
            &[(1, "lint", done), (3, REQUIRED_CHECK, done)],
            true,
        ),
        (
            "the required run is renamed",
            &[(1, "lint", done), (3, "other", done)],
            true,
        ),
        (
            "the required run is back",
            &[(1, "lint", done), (4, REQUIRED_CHECK, None)],
            true,
        ),
        ("the required run is gone", &[(1, "lint", done)], true),
    ] {
        request.deliver(runs).await;
        let expected = if announced { vec![changed()] } else { vec![] };
        assert_eq!(heard(&mut events), expected, "{step}");
    }

    let admin = state.metadata.admin();
    admin
        .execute_for_tests("UPDATE scope_requests SET audience = 'not a view'")
        .await
        .unwrap();
    let tested = request.tested().await;
    request.fake.report_check_runs(
        &tested,
        vec![check_run(5, REQUIRED_CHECK, &tested, Some("failure"))],
    );
    deliver_check_run(state, GITHUB_REPOSITORY_ID, &tested).await;
    assert_eq!(
        heard(&mut events),
        [RepoChangeKind::RepositoryChanged {
            reason: "request-checks-updated".into(),
            request_view: None,
        }]
    );
}
