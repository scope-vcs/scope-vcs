use super::*;
use crate::requests::RequestMergeSubject;
use crate::requests::{
    GitHubCheckConclusion, GitHubCheckResults, GitHubCheckRun, GitHubCheckStatus, RequestCheck,
    RequestCheckEvaluationState, RequestCheckResults,
    fixtures::{self},
};

mod check_failures;
mod stacks;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
fn check_context(request_id: &str, head: &str) -> crate::requests::RequestCheckContext {
    crate::requests::RequestCheckContext::new(request_id, "revision_1", head, 1, "c".repeat(40))
        .unwrap()
}

const OTHER_HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn results(conclusions: &[(&str, GitHubCheckConclusion)]) -> RequestCheckResults {
    RequestCheckResults {
        github: GitHubCheckResults::Connected(
            conclusions
                .iter()
                .enumerate()
                .map(|(index, (name, conclusion))| GitHubCheckRun {
                    commit_oid: HEAD.into(),
                    name: name.to_string(),
                    github_check_run_id: index as u64 + 1,
                    status: GitHubCheckStatus::Completed,
                    conclusion: Some(*conclusion),
                    details_url: None,
                    check_suite_id: None,
                })
                .collect(),
        ),
        withheld_from_github: Vec::new(),
        canonical_main_oid: None,
    }
}

fn github_check(name: char) -> RequestCheck {
    RequestCheck {
        name: name.to_string(),
    }
}

fn open_request() -> Request {
    Request {
        change: Some(crate::requests::RequestChange {
            head_oid: HEAD.into(),
            pushed_at_unix: Some(1),
            ..crate::requests::RequestChange::on_main(
                fixtures::open_request().branch_name().unwrap().to_string(),
                &"c".repeat(40),
            )
        }),
        activity_version: 2,
        lifecycle: crate::requests::RequestLifecycle {
            submitted_at_unix: Some(2),
            ..fixtures::open_request().lifecycle
        },
        created_at_unix: 1,
        updated_at_unix: 2,
        ..fixtures::open_request()
    }
}

fn revision(head_oid: &str) -> RequestRevision {
    RequestRevision {
        base_version: 1,
        id: "revision_1".into(),
        request_id: "request_1".into(),
        position: 2,
        actor_user_id: Some("author".into()),
        old_head_oid: "base".into(),
        new_head_oid: head_oid.into(),
        base: crate::requests::RequestBase::Main {
            review_base_oid: "c".repeat(40),
        },
        main_ancestor_oid: "c".repeat(40),
        rewrote_history: false,
        created_at_unix: 2,
    }
}

fn authorize_input() -> AuthorizeRequestAutoMergeInput {
    AuthorizeRequestAutoMergeInput {
        id: "auto_merge_1".into(),
        repo_id: "owner/repo".into(),
        repository_incarnation_id: "incarnation_1".into(),
        request_id: "request_1".into(),
        actor_user_id: "maintainer".into(),
        readiness: RequestAutoMergeReadiness::Waiting(RequestAutoMergeWaitingReason::ChecksPending),
        expected_revision_id: "revision_1".into(),
        expected_head_oid: HEAD.into(),
        event_id: "event_auto_merge_enabled".into(),
        now_unix: 3,
    }
}

fn active_intent() -> RequestAutoMergeIntent {
    authorize_request_auto_merge(
        &open_request(),
        fixtures::owner_actor(),
        &revision(HEAD),
        None,
        authorize_input(),
    )
    .unwrap()
    .intent
}

#[test]
fn authorize_is_bound_to_the_exact_revision_and_head() {
    let mut request = open_request();
    request.updated_at_unix = 10;
    let enabled = authorize_request_auto_merge(
        &request,
        fixtures::owner_actor(),
        &revision(HEAD),
        None,
        authorize_input(),
    )
    .unwrap();
    assert_eq!(enabled.intent.status, RequestAutoMergeIntentStatus::Active);
    assert_eq!(enabled.event.kind, RequestEventKind::AutoMergeEnabled);
    assert_eq!(enabled.request.activity_version, 3);

    let mut stale_revision = authorize_input();
    stale_revision.expected_revision_id = "revision_0".into();
    assert!(
        authorize_request_auto_merge(
            &request,
            fixtures::owner_actor(),
            &revision(HEAD),
            None,
            stale_revision
        )
        .is_err()
    );
    let mut stale_head = authorize_input();
    stale_head.expected_head_oid = OTHER_HEAD.into();
    assert!(
        authorize_request_auto_merge(
            &request,
            fixtures::owner_actor(),
            &revision(HEAD),
            None,
            stale_head
        )
        .is_err()
    );
    assert!(
        authorize_request_auto_merge(
            &request,
            fixtures::owner_actor(),
            &revision(HEAD),
            Some(&active_intent()),
            authorize_input(),
        )
        .is_err()
    );
}

#[test]
fn revision_identity_prevents_a_b_a_authorization_reuse() {
    let request = open_request();
    let mut later_same_head = revision(HEAD);
    later_same_head.id = "revision_3".into();
    assert!(
        authorize_request_auto_merge(
            &request,
            fixtures::owner_actor(),
            &later_same_head,
            None,
            authorize_input()
        )
        .is_err()
    );
}

#[test]
fn cancellation_is_fenced_and_terminal() {
    let request = open_request();
    let intent = active_intent();
    let input = CancelRequestAutoMergeInput {
        request_id: request.id.clone(),
        actor_user_id: "other-maintainer".into(),
        actor_is_maintainer: true,
        expected_intent_id: intent.id.clone(),
        event_id: "event_cancel".into(),
        now_unix: 4,
    };
    let cancelled = cancel_request_auto_merge(&request, &intent, input.clone()).unwrap();
    assert_eq!(
        cancelled.intent.status,
        RequestAutoMergeIntentStatus::Cancelled
    );
    assert_eq!(
        cancelled.event.actor_user_id.as_deref(),
        Some("other-maintainer")
    );
    assert!(cancel_request_auto_merge(&request, &cancelled.intent, input).is_err());
}

#[test]
fn fulfillment_requires_the_authorized_merge_to_be_committed() {
    let mut request = open_request();
    let intent = active_intent();
    assert!(
        fulfill_request_auto_merge(
            &request,
            &intent,
            OTHER_HEAD.into(),
            "event_fulfilled".into(),
            4,
        )
        .is_err()
    );

    request.lifecycle.merged_at_unix = Some(4);
    request.lifecycle.merged_by_user_id = Some(intent.actor_user_id.clone());
    request.lifecycle.merged_head_oid = Some(intent.head_oid.clone());
    request.lifecycle.merged_main_oid = Some(OTHER_HEAD.into());
    request.updated_at_unix = 4;
    let fulfilled = fulfill_request_auto_merge(
        &request,
        &intent,
        OTHER_HEAD.into(),
        "event_fulfilled".into(),
        4,
    )
    .unwrap();
    assert_eq!(
        fulfilled.intent.status,
        RequestAutoMergeIntentStatus::Fulfilled
    );
    assert_eq!(fulfilled.event.kind, RequestEventKind::AutoMergeFulfilled);
}

#[test]
fn a_terminal_check_result_stops_the_intent_permanently() {
    let mut request = open_request();
    request.updated_at_unix = 10;
    let intent = active_intent();
    let stopped = stop_request_auto_merge(
        &request,
        &intent,
        RequestAutoMergeStopReason::ChecksFailed,
        "event_stop".into(),
        4,
    )
    .unwrap();
    assert_eq!(stopped.intent.status, RequestAutoMergeIntentStatus::Stopped);
    assert_eq!(stopped.request.updated_at_unix, 10);
    assert_eq!(
        stopped.intent.reason,
        Some(RequestAutoMergeStopReason::ChecksFailed)
    );
    assert!(
        stop_request_auto_merge(
            &stopped.request,
            &stopped.intent,
            RequestAutoMergeStopReason::ChecksFailed,
            "event_retry_stop".into(),
            5,
        )
        .is_err()
    );
}

#[test]
fn unattended_readiness_requires_an_explicit_evaluation() {
    assert_eq!(
        readiness("request_1", HEAD, None, &results(&[])),
        RequestAutoMergeReadiness::Waiting(RequestAutoMergeWaitingReason::CheckEvaluationMissing)
    );
    let no_checks =
        RequestCheckEvaluation::no_checks(&check_context("request_1", HEAD), 3).unwrap();
    assert_eq!(
        readiness("request_1", HEAD, Some(&no_checks), &results(&[])),
        RequestAutoMergeReadiness::Ready
    );
    let configuration_error = RequestCheckEvaluation::configuration_error(
        &check_context("request_1", HEAD),
        "bad workflow",
        3,
    )
    .unwrap();
    assert_eq!(
        readiness("request_1", HEAD, Some(&configuration_error), &results(&[])),
        RequestAutoMergeReadiness::Stop(RequestAutoMergeStopReason::ChecksConfigurationError)
    );
}

#[test]
fn failed_check_is_a_stop_even_if_a_retry_could_later_succeed() {
    let evaluation = RequestCheckEvaluation::started(
        &check_context("request_1", HEAD),
        vec![github_check('c')],
        3,
    )
    .unwrap();
    assert_eq!(
        readiness(
            "request_1",
            HEAD,
            Some(&evaluation),
            &results(&[("c", GitHubCheckConclusion::Failure)]),
        ),
        RequestAutoMergeReadiness::Stop(RequestAutoMergeStopReason::ChecksFailed)
    );
    assert_eq!(
        readiness(
            "request_1",
            HEAD,
            Some(&evaluation),
            &results(&[("c", GitHubCheckConclusion::Success)]),
        ),
        RequestAutoMergeReadiness::Ready
    );
}

#[test]
fn only_open_requests_with_a_current_revision_and_maintainer_can_enable() {
    let waiting = RequestAutoMergeReadiness::Waiting(RequestAutoMergeWaitingReason::ChecksPending);
    let mut request = open_request();
    assert!(request_auto_merge_can_enable(
        &request,
        Some(&revision(HEAD)),
        None,
        waiting,
        fixtures::owner_viewer("maintainer"),
        fixtures::actor_views(),
    ));
    assert!(!request_auto_merge_can_enable(
        &request,
        Some(&revision(HEAD)),
        None,
        waiting,
        fixtures::public_viewer("maintainer"),
        fixtures::actor_views(),
    ));
    request.lifecycle.closed_at_unix = Some(3);
    request.lifecycle.closed_by_user_id = Some("maintainer".into());
    request.updated_at_unix = 3;
    assert!(!request_auto_merge_can_enable(
        &request,
        Some(&revision(HEAD)),
        None,
        waiting,
        fixtures::owner_viewer("maintainer"),
        fixtures::actor_views(),
    ));
}

#[test]
fn auto_merge_is_offered_only_while_checks_are_undecided() {
    let request = open_request();
    for readiness in [
        RequestAutoMergeReadiness::Ready,
        RequestAutoMergeReadiness::Stop(RequestAutoMergeStopReason::ChecksFailed),
        RequestAutoMergeReadiness::Stop(RequestAutoMergeStopReason::ChecksConfigurationError),
    ] {
        assert!(!request_auto_merge_can_enable(
            &request,
            Some(&revision(HEAD)),
            None,
            readiness,
            fixtures::owner_viewer("maintainer"),
            fixtures::actor_views(),
        ));
    }
}

#[test]
fn review_bots_hold_auto_merge_without_stopping_it() {
    use crate::requests::{RequestChecksOutcome, RequestReviewsOutcome};
    let mut request = open_request();
    request.view = crate::views::ViewId::private();
    for (reviews, message) in [
        (
            RequestReviewsOutcome::Pending,
            "Waiting for required review bots to finish",
        ),
        (
            RequestReviewsOutcome::FindingsOpen,
            "Waiting for review bot discussions to be resolved",
        ),
    ] {
        assert_eq!(
            gate_readiness(&request, RequestChecksOutcome::Clear, reviews).waiting_reason_message(),
            Some(message)
        );
    }
}

#[test]
fn evaluation_state_is_explicitly_interpreted() {
    let awaiting = RequestCheckEvaluation::awaiting_approval(
        &check_context("request_1", HEAD),
        vec![github_check('d')],
        3,
    )
    .unwrap();
    assert_eq!(
        awaiting.state,
        RequestCheckEvaluationState::AwaitingApproval
    );
    assert_eq!(
        readiness("request_1", HEAD, Some(&awaiting), &results(&[])).waiting_reason_message(),
        Some("Waiting for CI approval")
    );
}

fn readiness(
    request_id: &str,
    head_oid: &str,
    evaluation: Option<&RequestCheckEvaluation>,
    results: &RequestCheckResults,
) -> RequestAutoMergeReadiness {
    let mut request = open_request();
    request.id = request_id.to_string();
    request.change_mut().unwrap().head_oid = head_oid.to_string();
    request_readiness(
        &request,
        crate::requests::request_checks_outcome(request_id, head_oid, evaluation, results),
    )
}

fn request_readiness(
    request: &Request,
    checks: crate::requests::RequestChecksOutcome,
) -> RequestAutoMergeReadiness {
    gate_readiness(
        request,
        checks,
        crate::requests::RequestReviewsOutcome::Clear,
    )
}

fn gate_readiness(
    request: &Request,
    checks: crate::requests::RequestChecksOutcome,
    reviews: crate::requests::RequestReviewsOutcome,
) -> RequestAutoMergeReadiness {
    let access = crate::requests::fixtures::access(
        crate::repository::access::RepositoryActor::Owner,
        crate::views::ViewId::private(),
        true,
    );
    let viewer = crate::requests::RequestViewer::new(access, Some("maintainer"), false);
    let views = crate::requests::fixtures::views_with_agent();
    request_auto_merge_readiness(crate::requests::evaluate_merge_gate(
        crate::requests::MergeGateInput::RequestMerge {
            repository_lifecycle: crate::repository::RepoLifecycleState::Ready,
            subject: RequestMergeSubject::new(request, &Default::default()),
            viewer: &viewer,
            views: &views,
            checks,
            reviews,
        },
    ))
}
