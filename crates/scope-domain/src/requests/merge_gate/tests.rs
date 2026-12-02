use super::*;
use crate::repository::access::RepositoryActor;
use crate::requests::fixtures::{access, open_request};

#[test]
fn direct_main_authority_preserves_push_permission_without_clearing_request_checks() {
    let views = Views::builtin();
    let owner = access(RepositoryActor::Owner, ViewId::private(), true);
    let viewer = RequestViewer::new(owner.clone(), Some("owner"), false);
    let request = open_request();
    let request_merge = evaluate_merge_gate(MergeGateInput::RequestMerge {
        repository_lifecycle: RepoLifecycleState::Ready,
        subject: RequestMergeSubject::new(&request, &Default::default()),
        viewer: &viewer,
        views: &views,
        checks: RequestChecksOutcome::Failed,
        reviews: RequestReviewsOutcome::Clear,
    });
    assert_eq!(request_merge.authority(), None);
    assert_eq!(
        request_merge.request_mergeability().unwrap().status,
        RequestMergeabilityStatus::ChecksFailed
    );
    let direct_main = evaluate_merge_gate(MergeGateInput::AuthorizedMainPush {
        repository_lifecycle: RepoLifecycleState::Ready,
        access: &owner,
        views: &views,
    });
    assert_eq!(
        direct_main.authority(),
        Some(MergeGateAuthority::AuthorizedMainPush)
    );
    assert_eq!(direct_main.request_mergeability(), None);
    for (denied, native_authority) in [
        (
            access(RepositoryActor::Member, ViewId::private(), false),
            Some(MergeGateAuthority::RequestMerge),
        ),
        (
            access(RepositoryActor::Member, ViewId::public(), true),
            None,
        ),
        (
            access(RepositoryActor::Public, ViewId::public(), true),
            None,
        ),
    ] {
        assert_eq!(
            evaluate_merge_gate(MergeGateInput::AuthorizedMainPush {
                repository_lifecycle: RepoLifecycleState::Ready,
                access: &denied,
                views: &views,
            })
            .authority(),
            None
        );
        let viewer = RequestViewer::new(denied, Some("other"), false);
        for kind in [MainAdvanceKind::Push, MainAdvanceKind::NativeMerge] {
            assert_eq!(
                kind.landing_gate(RepoLifecycleState::Ready, &request, &viewer, &views)
                    .authority(),
                match kind {
                    MainAdvanceKind::NativeMerge => native_authority,
                    MainAdvanceKind::Push => None,
                }
            );
        }
    }
}

#[test]
fn narrow_view_merge_authority_requires_the_current_author_and_push_grant() {
    let request = open_request();
    let views = Views::builtin();
    for (user, can_push, expected) in [
        ("author", true, Some(MergeGateAuthority::RequestMerge)),
        ("other", true, None),
        ("author", false, None),
    ] {
        let viewer = RequestViewer::new(
            access(RepositoryActor::Member, ViewId::public(), can_push),
            Some(user),
            false,
        );
        assert_eq!(
            evaluate_merge_gate(MergeGateInput::RequestMerge {
                repository_lifecycle: RepoLifecycleState::Ready,
                subject: RequestMergeSubject::new(&request, &Default::default()),
                viewer: &viewer,
                views: &views,
                checks: RequestChecksOutcome::Clear,
                reviews: RequestReviewsOutcome::Clear,
            })
            .authority(),
            expected
        );
    }
}

#[test]
fn review_bots_wait_behind_ci_and_open_findings_yield_only_to_failed_ci() {
    use crate::requests::RequestStackStatus;
    use RequestChecksOutcome as Checks;
    use RequestMergeabilityStatus as Status;
    use RequestReviewsOutcome as Reviews;
    let views = Views::builtin();
    let viewer = RequestViewer::new(
        access(RepositoryActor::Owner, ViewId::private(), true),
        Some("owner"),
        false,
    );
    let mut request = open_request();
    request.view = ViewId::private();
    let status = |request: &Request, checks, reviews| {
        evaluate_merge_gate(MergeGateInput::RequestMerge {
            repository_lifecycle: RepoLifecycleState::Ready,
            subject: RequestMergeSubject::new(request, &Default::default()),
            viewer: &viewer,
            views: &views,
            checks,
            reviews,
        })
        .request_mergeability()
        .unwrap()
        .status
    };
    for (checks, reviews, expected) in [
        (Checks::Clear, Reviews::Clear, Status::Ready),
        (Checks::Clear, Reviews::Pending, Status::ReviewsPending),
        (Checks::Pending, Reviews::Pending, Status::ChecksPending),
        (
            Checks::NotEvaluated,
            Reviews::Pending,
            Status::ChecksNotEvaluated,
        ),
        (
            Checks::AwaitingApproval,
            Reviews::Pending,
            Status::ChecksAwaitingApproval,
        ),
        (
            Checks::Clear,
            Reviews::FindingsOpen,
            Status::ReviewFindingsOpen,
        ),
        (
            Checks::Pending,
            Reviews::FindingsOpen,
            Status::ReviewFindingsOpen,
        ),
        (Checks::Failed, Reviews::FindingsOpen, Status::ChecksFailed),
        (Checks::Failed, Reviews::Pending, Status::ChecksFailed),
        (
            Checks::ConfigurationError,
            Reviews::FindingsOpen,
            Status::ChecksConfigurationError,
        ),
    ] {
        assert_eq!(
            status(&request, checks, reviews),
            expected,
            "{checks:?} {reviews:?}"
        );
    }
    request.change_mut().unwrap().stack_status = RequestStackStatus::WaitingForParent;
    assert_eq!(
        status(&request, Checks::Clear, Reviews::Pending),
        Status::WaitingForParent
    );
    assert_eq!(
        status(&request, Checks::Clear, Reviews::FindingsOpen),
        Status::ReviewFindingsOpen
    );
}

#[test]
fn clear_checks_cannot_authorize_a_child_before_containing_parent_landing() {
    use crate::requests::RequestStackStatus;
    let views = Views::builtin();
    let viewer = RequestViewer::new(
        access(RepositoryActor::Owner, ViewId::private(), true),
        Some("owner"),
        false,
    );
    let mut request = open_request();
    request.view = ViewId::private();
    for (stack_status, expected) in [
        (RequestStackStatus::Main, RequestMergeabilityStatus::Ready),
        (
            RequestStackStatus::WaitingForParent,
            RequestMergeabilityStatus::WaitingForParent,
        ),
        (
            RequestStackStatus::ParentExtended,
            RequestMergeabilityStatus::WaitingForParent,
        ),
        (
            RequestStackStatus::ParentRewritten,
            RequestMergeabilityStatus::ParentRewritten,
        ),
        (
            RequestStackStatus::ParentClosed,
            RequestMergeabilityStatus::ParentClosed,
        ),
        (
            RequestStackStatus::AncestorBlocked,
            RequestMergeabilityStatus::AncestorBlocked,
        ),
        (
            RequestStackStatus::IntegrationConflict,
            RequestMergeabilityStatus::IntegrationConflict,
        ),
        (
            RequestStackStatus::NeedsMainUpdate,
            RequestMergeabilityStatus::NeedsMainUpdate,
        ),
    ] {
        request.change_mut().unwrap().stack_status = stack_status;
        let gate = evaluate_merge_gate(MergeGateInput::RequestMerge {
            repository_lifecycle: RepoLifecycleState::Ready,
            subject: RequestMergeSubject::new(&request, &Default::default()),
            viewer: &viewer,
            views: &views,
            checks: RequestChecksOutcome::Clear,
            reviews: RequestReviewsOutcome::Clear,
        });
        assert_eq!(gate.request_mergeability().unwrap().status, expected);
        assert_eq!(
            gate.authority().is_some(),
            stack_status == RequestStackStatus::Main
        );
    }
}

#[test]
fn containing_main_completion_requires_head_proof_and_defers_every_unlanded_parent() {
    use crate::requests::{RequestBase, RequestStackStatus};
    let mut child = open_request();
    child.view = crate::views::ViewId::private();
    child.change_mut().unwrap().base = RequestBase::Request {
        request_id: "parent".into(),
        revision_id: "parent-revision".into(),
        head_oid: "parent-head".into(),
    };
    child.change_mut().unwrap().stack_depth = 2;
    for status in [
        RequestStackStatus::WaitingForParent,
        RequestStackStatus::ParentExtended,
        RequestStackStatus::ParentRewritten,
        RequestStackStatus::ParentClosed,
        RequestStackStatus::AncestorBlocked,
        RequestStackStatus::IntegrationConflict,
    ] {
        child.change_mut().unwrap().stack_status = status;
        assert_eq!(
            request_main_push_completion(&child, containing_main(false))
                .unwrap_err()
                .message,
            "containing main must contain the request head"
        );
        assert_eq!(
            request_main_push_completion(&child, containing_main(true)).unwrap(),
            RequestMainPushCompletion::DeferUntilParentLands
        );
    }
    child.change_mut().unwrap().base = RequestBase::Main {
        review_base_oid: "main".into(),
    };
    for status in [
        RequestStackStatus::Main,
        RequestStackStatus::IntegrationConflict,
        RequestStackStatus::NeedsMainUpdate,
    ] {
        child.change_mut().unwrap().stack_status = status;
        assert_eq!(
            request_main_push_completion(&child, containing_main(true)).unwrap(),
            RequestMainPushCompletion::Complete
        );
    }
}

fn containing_main(contains_request_head: bool) -> crate::requests::MergeRequestLanding<'static> {
    crate::requests::MergeRequestLanding::ContainingMain {
        contains_request_head,
    }
}

#[test]
fn main_request_needs_a_main_update_once_its_view_main_moves_past_the_contained_main() {
    use crate::requests::{
        RequestAutoMergeReadiness, RequestAutoMergeStopReason, RequestViewMains,
        request_auto_merge_readiness,
    };
    let views = Views::builtin();
    let viewer = RequestViewer::new(
        access(RepositoryActor::Owner, ViewId::private(), true),
        Some("owner"),
        false,
    );
    let moved = |view: ViewId| {
        RequestViewMains::new(
            &crate::views::Views::builtin(),
            [(view, "moved".to_string())],
        )
    };
    for (view, view_mains, expected) in [
        (
            ViewId::public(),
            moved(ViewId::public()),
            RequestMergeabilityStatus::NeedsMainUpdate,
        ),
        (
            ViewId::public(),
            RequestViewMains::new(
                &crate::views::Views::builtin(),
                [(ViewId::public(), "base".to_string())],
            ),
            RequestMergeabilityStatus::Ready,
        ),
        (
            ViewId::public(),
            moved(ViewId::private()),
            RequestMergeabilityStatus::Ready,
        ),
        (
            ViewId::private(),
            moved(ViewId::private()),
            RequestMergeabilityStatus::Ready,
        ),
    ] {
        let mut request = open_request();
        request.view = view;
        let gate = evaluate_merge_gate(MergeGateInput::RequestMerge {
            repository_lifecycle: RepoLifecycleState::Ready,
            subject: RequestMergeSubject::new(&request, &view_mains),
            viewer: &viewer,
            views: &views,
            checks: RequestChecksOutcome::Clear,
            reviews: RequestReviewsOutcome::Clear,
        });
        let mergeability = gate.request_mergeability().unwrap();
        assert_eq!(mergeability.status, expected, "{view_mains:?}");
        let needs_main_update = expected == RequestMergeabilityStatus::NeedsMainUpdate;
        let contributor = RequestViewer::new(
            access(RepositoryActor::Public, ViewId::public(), false),
            Some("author"),
            false,
        );
        assert_eq!(
            crate::requests::request_mergeability(
                &request,
                &view_mains,
                &contributor,
                &views,
                RequestChecksOutcome::Clear,
                RequestReviewsOutcome::Clear,
                RepoLifecycleState::Ready,
            )
            .status,
            if needs_main_update {
                RequestMergeabilityStatus::NeedsMainUpdate
            } else {
                RequestMergeabilityStatus::NotMaintainer
            },
            "{view_mains:?}"
        );
        assert_eq!(
            mergeability.reason,
            needs_main_update.then_some("request must contain the latest view main")
        );
        assert_eq!(
            gate.refusal(),
            needs_main_update.then_some(
                "Request view main moved. Run scope request restack, then scope request push."
            )
        );
        assert_eq!(
            request_auto_merge_readiness(gate),
            if needs_main_update {
                RequestAutoMergeReadiness::Stop(RequestAutoMergeStopReason::NeedsMainUpdate)
            } else {
                RequestAutoMergeReadiness::Ready
            }
        );
    }
}
