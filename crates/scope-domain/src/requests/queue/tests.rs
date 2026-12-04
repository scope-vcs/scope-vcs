use super::*;
use crate::error::DomainErrorKind;
use crate::repository::access::RepositoryActor;
use crate::requests::fixtures::{access, actor_views, asked_request, open_request};
use crate::views::ViewId;

#[test]
fn groups_split_active_rows_by_who_acts_next() {
    use RequestAttentionReason as Reason;
    use RequestQueueGroup::{NeedsYou, Waiting};
    use RequestQueueNextStep as Step;
    for (reason, step, maintainer, expected) in [
        (Reason::Invited, Step::Review, false, NeedsYou),
        (Reason::Claimed, Step::Review, false, NeedsYou),
        (Reason::NewActivity, Step::Wait, true, NeedsYou),
        (Reason::Restored, Step::Wait, true, NeedsYou),
        (Reason::SnoozeExpired, Step::Wait, true, NeedsYou),
        (Reason::Authored, Step::FixChecks, false, Waiting),
        (Reason::Authored, Step::FixChecks, true, NeedsYou),
        (Reason::Authored, Step::Merge, true, NeedsYou),
        (Reason::Authored, Step::Wait, true, Waiting),
        (Reason::Authored, Step::Submit, true, NeedsYou),
        (Reason::Authored, Step::ApproveChecks, true, NeedsYou),
    ] {
        assert_eq!(
            request_queue_group(RequestQueueSection::Active, reason, step, maintainer),
            expected,
            "{reason:?} {step:?} maintainer={maintainer}"
        );
    }
    for (section, expected) in [
        (RequestQueueSection::Unclaimed, RequestQueueGroup::Unclaimed),
        (RequestQueueSection::SetAside, RequestQueueGroup::SetAside),
        (RequestQueueSection::Done, RequestQueueGroup::Done),
    ] {
        assert_eq!(
            request_queue_group(section, Reason::Settled, Step::Wait, true),
            expected
        );
    }
}

#[test]
fn a_stack_shows_with_its_member_that_needs_you_and_others_keep_their_group() {
    use RequestQueueGroup::{NeedsYou, SetAside, Waiting};
    let member = |request_id, parent_request_id, group| RequestQueueStackMember {
        request_id,
        parent_request_id,
        group,
    };
    let members = [
        member("parent", None, Waiting),
        member("child", Some("parent"), NeedsYou),
        member("grandchild", Some("child"), Waiting),
        member("sibling", Some("parent"), Waiting),
        member("waiting", None, Waiting),
        member("orphan", Some("elsewhere"), Waiting),
        member("off-page-sibling", Some("off-page"), NeedsYou),
        member("off-page-waiting", Some("off-page"), Waiting),
        member("set-aside", Some("parent"), SetAside),
        member("alone", None, NeedsYou),
        member("alone-child", Some("alone"), SetAside),
    ];
    assert_eq!(
        request_queue_stack_groups(&members),
        [
            NeedsYou, NeedsYou, NeedsYou, NeedsYou, Waiting, Waiting, NeedsYou, NeedsYou, SetAside,
            NeedsYou, SetAside,
        ]
    );
}

#[test]
fn next_step_follows_readiness_for_the_author_and_attention_for_others() {
    use RequestAttentionReason as Reason;
    use RequestMergeabilityStatus as Status;
    use RequestQueueNextStep as Step;
    let author = Some("author");
    let maintainer = ViewerAbilities {
        merge: true,
        approve_pending_checks: false,
    };
    let approver = ViewerAbilities {
        merge: false,
        approve_pending_checks: true,
    };
    let contributor = ViewerAbilities {
        merge: false,
        approve_pending_checks: false,
    };
    for (status, viewer, expected) in [
        (Status::Ready, maintainer, Step::Merge),
        (Status::Ready, contributor, Step::Wait),
        (Status::ChecksFailed, maintainer, Step::FixChecks),
        (Status::IntegrationConflict, maintainer, Step::Update),
        (Status::NoChangeYet, maintainer, Step::Update),
        (Status::ChecksPending, maintainer, Step::Wait),
        (
            Status::ChecksAwaitingApproval,
            approver,
            Step::ApproveChecks,
        ),
        (Status::ChecksAwaitingApproval, contributor, Step::Wait),
        (Status::WaitingForParent, approver, Step::ApproveChecks),
        (Status::AncestorBlocked, approver, Step::ApproveChecks),
        (Status::WaitingForParent, maintainer, Step::Wait),
        (Status::ParentRewritten, approver, Step::Update),
        (Status::Draft, contributor, Step::Submit),
        (Status::MissingRequestBranch, contributor, Step::Update),
    ] {
        assert_eq!(
            next_step_for(author, author, Reason::NewActivity, status, viewer),
            expected,
            "{status:?} merge={} approve_pending_checks={}",
            viewer.merge,
            viewer.approve_pending_checks
        );
    }
    for (reason, expected) in [
        (Reason::Invited, Step::Review),
        (Reason::NewActivity, Step::Reply),
        (Reason::Restored, Step::Revisit),
        (Reason::ClaimedElsewhere, Step::Wait),
        (Reason::Merged, Step::Done),
    ] {
        assert_eq!(
            next_step_for(
                author,
                Some("reviewer"),
                reason,
                Status::ChecksFailed,
                maintainer
            ),
            expected,
            "{reason:?}"
        );
    }
    assert_eq!(
        next_step_for(author, author, Reason::Closed, Status::Closed, contributor),
        Step::Done
    );
    assert_eq!(
        next_step_for(None, None, Reason::Open, Status::Ready, contributor),
        Step::Wait
    );
}

#[test]
fn personal_set_aside_precedes_retained_claim_and_other_activity_reactivates() {
    let request = open_request();
    let waiting = attention(&request, RequestAttentionState::Waiting);
    let claim = RequestClaim {
        request_id: request.id.clone(),
        claimer_user_id: "maintainer".into(),
        claimed_at_unix: 1,
        updated_at_unix: 1,
    };
    let classified = classify_request_queue_item(RequestQueueFacts {
        request_state: request.state(),
        request_activity_version: request.activity_version,
        request_author_user_id: request.author_user_id.as_deref(),
        viewer_user_id: Some("maintainer"),
        viewer_is_maintainer: true,
        viewer_is_invitee: false,
        attention: Some(&waiting),
        claim: Some(&claim),
        now_unix: 10,
    });
    assert_eq!(classified.section, RequestQueueSection::SetAside);

    assert!(reactivate_request_attention(&waiting, "maintainer", 4, 11).is_none());
    let active = reactivate_request_attention(&waiting, "author", 4, 11).unwrap();
    assert_eq!(active.state, RequestAttentionState::Active);
    assert_eq!(active.reason, RequestAttentionReason::NewActivity);
}

#[test]
fn snooze_expiry_is_active_without_rewriting_the_checkpoint() {
    let request = open_request();
    let mut snoozed = attention(&request, RequestAttentionState::Snoozed);
    snoozed.reason = RequestAttentionReason::Snoozed;
    snoozed.snoozed_until_unix = Some(10);
    let classified = classify_request_queue_item(RequestQueueFacts {
        request_state: request.state(),
        request_activity_version: request.activity_version,
        request_author_user_id: request.author_user_id.as_deref(),
        viewer_user_id: Some("maintainer"),
        viewer_is_maintainer: true,
        viewer_is_invitee: false,
        attention: Some(&snoozed),
        claim: None,
        now_unix: 10,
    });
    assert_eq!(classified.section, RequestQueueSection::Active);
    assert_eq!(classified.reason, RequestAttentionReason::SnoozeExpired);
    assert_eq!(
        reactivate_request_attention(&snoozed, "author", 4, 9)
            .unwrap()
            .reason,
        RequestAttentionReason::NewActivity
    );
}

#[test]
fn acknowledging_clears_only_an_ended_snooze_and_keeps_the_claim() {
    let request = open_request();
    let claim = RequestClaim {
        request_id: request.id.clone(),
        claimer_user_id: "other-maintainer".into(),
        claimed_at_unix: 1,
        updated_at_unix: 1,
    };
    let mut snoozed = attention(&request, RequestAttentionState::Snoozed);
    snoozed.snoozed_until_unix = Some(10);
    let acknowledge = |existing_attention, now_unix| {
        apply_request_attention_action(ApplyRequestAttentionInput {
            request: &request,
            actor_user_id: "maintainer",
            actor_is_maintainer: true,
            expected_activity_version: request.activity_version,
            existing_attention,
            existing_claim: Some(&claim),
            action: RequestAttentionAction::Acknowledge,
            now_unix,
        })
    };

    for existing_attention in [Some(&snoozed), None] {
        assert_eq!(
            acknowledge(existing_attention, 10).unwrap(),
            RequestAttentionMutation {
                attention: None,
                claim: Some(claim.clone())
            }
        );
    }
    assert_eq!(
        acknowledge(Some(&snoozed), 9).unwrap_err().kind,
        DomainErrorKind::Conflict
    );
    let active = attention(&request, RequestAttentionState::Active);
    assert_eq!(
        acknowledge(Some(&active), 10).unwrap_err().kind,
        DomainErrorKind::Conflict
    );
}

#[test]
fn another_maintainers_claim_is_set_aside_and_cannot_be_reclaimed() {
    let request = open_request();
    let claim = RequestClaim {
        request_id: request.id.clone(),
        claimer_user_id: "other-maintainer".into(),
        claimed_at_unix: 1,
        updated_at_unix: 1,
    };
    let classified = classify_request_queue_item(RequestQueueFacts {
        request_state: request.state(),
        request_activity_version: request.activity_version,
        request_author_user_id: request.author_user_id.as_deref(),
        viewer_user_id: Some("maintainer"),
        viewer_is_maintainer: true,
        viewer_is_invitee: false,
        attention: None,
        claim: Some(&claim),
        now_unix: 10,
    });
    assert_eq!(classified.section, RequestQueueSection::SetAside);
    assert_eq!(classified.reason, RequestAttentionReason::ClaimedElsewhere);
    assert!(!classified.can_claim);
    assert!(!classified.can_set_aside);

    let error = apply_request_attention_action(ApplyRequestAttentionInput {
        request: &request,
        actor_user_id: "maintainer",
        actor_is_maintainer: true,
        expected_activity_version: request.activity_version,
        existing_attention: None,
        existing_claim: Some(&claim),
        action: RequestAttentionAction::Claim,
        now_unix: 10,
    })
    .unwrap_err();
    assert_eq!(error.kind, DomainErrorKind::Conflict);
}

#[test]
fn release_requires_the_viewers_own_claim_and_returns_the_request_to_unclaimed() {
    let request = open_request();
    let claim = RequestClaim {
        request_id: request.id.clone(),
        claimer_user_id: "maintainer".into(),
        claimed_at_unix: 1,
        updated_at_unix: 1,
    };
    let classified = classify_request_queue_item(RequestQueueFacts {
        request_state: request.state(),
        request_activity_version: request.activity_version,
        request_author_user_id: request.author_user_id.as_deref(),
        viewer_user_id: Some("maintainer"),
        viewer_is_maintainer: true,
        viewer_is_invitee: false,
        attention: None,
        claim: Some(&claim),
        now_unix: 10,
    });
    assert_eq!(classified.reason, RequestAttentionReason::Claimed);
    assert!(classified.can_release);

    let released = apply_request_attention_action(ApplyRequestAttentionInput {
        request: &request,
        actor_user_id: "maintainer",
        actor_is_maintainer: true,
        expected_activity_version: request.activity_version,
        existing_attention: None,
        existing_claim: Some(&claim),
        action: RequestAttentionAction::Release,
        now_unix: 10,
    })
    .unwrap();
    assert_eq!(
        released,
        RequestAttentionMutation {
            attention: None,
            claim: None
        }
    );

    for existing_claim in [None, Some(&claim)] {
        let error = apply_request_attention_action(ApplyRequestAttentionInput {
            request: &request,
            actor_user_id: "other-maintainer",
            actor_is_maintainer: true,
            expected_activity_version: request.activity_version,
            existing_attention: None,
            existing_claim,
            action: RequestAttentionAction::Release,
            now_unix: 10,
        })
        .unwrap_err();
        assert_eq!(error.kind, DomainErrorKind::Conflict);
    }
}

#[test]
fn restore_requires_a_current_set_aside_state() {
    let request = open_request();
    let active = attention(&request, RequestAttentionState::Active);
    let error = apply_request_attention_action(ApplyRequestAttentionInput {
        request: &request,
        actor_user_id: "maintainer",
        actor_is_maintainer: true,
        expected_activity_version: request.activity_version,
        existing_attention: Some(&active),
        existing_claim: None,
        action: RequestAttentionAction::Restore,
        now_unix: 10,
    })
    .unwrap_err();
    assert_eq!(error.kind, DomainErrorKind::Conflict);
}

#[test]
fn every_attention_write_advances_the_revision() {
    let request = open_request();
    let settle = |existing: Option<&RequestAttention>| {
        apply_request_attention_action(ApplyRequestAttentionInput {
            request: &request,
            actor_user_id: "maintainer",
            actor_is_maintainer: true,
            expected_activity_version: request.activity_version,
            existing_attention: existing,
            existing_claim: None,
            action: RequestAttentionAction::Settle,
            now_unix: 10,
        })
        .unwrap()
        .attention
        .unwrap()
    };
    let first = settle(None);
    assert_eq!(first.revision, 1);
    let reactivated =
        reactivate_request_attention(&first, "someone-else", request.activity_version + 1, 11)
            .unwrap();
    assert_eq!(reactivated.revision, 2);
    assert_eq!(settle(Some(&reactivated)).revision, 3);
}

#[test]
fn an_ask_is_set_aside_and_returns_like_an_open_request_but_cannot_be_claimed() {
    let ask = asked_request();
    assert_eq!(ask.state(), RequestState::Asked);
    let apply = |action, existing_attention: Option<&RequestAttention>| {
        apply_request_attention_action(ApplyRequestAttentionInput {
            request: &ask,
            actor_user_id: "maintainer",
            actor_is_maintainer: true,
            expected_activity_version: ask.activity_version,
            existing_attention,
            existing_claim: None,
            action,
            now_unix: 10,
        })
    };
    let place = |attention: Option<&RequestAttention>, now_unix| {
        classify_request_queue_item(RequestQueueFacts {
            request_state: ask.state(),
            request_activity_version: ask.activity_version,
            request_author_user_id: ask.author_user_id.as_deref(),
            viewer_user_id: Some("maintainer"),
            viewer_is_maintainer: true,
            viewer_is_invitee: false,
            attention,
            claim: None,
            now_unix,
        })
    };

    let unattended = place(None, 10);
    assert!(unattended.can_set_aside);
    assert!(!unattended.can_claim);
    for action in [
        RequestAttentionAction::Claim,
        RequestAttentionAction::Release,
    ] {
        assert_eq!(
            apply(action, None).unwrap_err().kind,
            DomainErrorKind::Conflict
        );
    }

    for action in [
        RequestAttentionAction::Wait,
        RequestAttentionAction::Settle,
        RequestAttentionAction::Snooze { until_unix: 20 },
    ] {
        let aside = apply(action, None).unwrap().attention.unwrap();
        let placed = place(Some(&aside), 10);
        assert_eq!(placed.section, RequestQueueSection::SetAside, "{action:?}");
        assert!(placed.can_restore, "{action:?}");
        let restored = apply(RequestAttentionAction::Restore, Some(&aside))
            .unwrap()
            .attention
            .unwrap();
        assert_eq!(restored.reason, RequestAttentionReason::Restored);
        assert_eq!(
            place(Some(&restored), 10).section,
            RequestQueueSection::Active
        );
    }

    let snoozed = apply(RequestAttentionAction::Snooze { until_unix: 20 }, None)
        .unwrap()
        .attention
        .unwrap();
    let woke = place(Some(&snoozed), 20);
    assert_eq!(woke.section, RequestQueueSection::Active);
    assert_eq!(woke.reason, RequestAttentionReason::SnoozeExpired);

    let membership = request_queue_membership(
        access(RepositoryActor::Member, ViewId::private(), true),
        Some("maintainer"),
        actor_views(),
    );
    assert!(!membership.includes(&ask, false, None));
    assert!(membership.includes(&ask, false, Some(&snoozed)));
}

#[test]
fn reply_wait_capability_requires_a_maintainer_and_an_open_request() {
    use crate::repository::access::RepositoryAccess;
    use crate::requests::{RequestViewer, request_policy};
    for state in [
        RequestState::Draft,
        RequestState::Open,
        RequestState::Closed,
        RequestState::Merged,
    ] {
        let mut request = open_request();
        request.lifecycle.submitted_at_unix = (state != RequestState::Draft).then_some(1);
        request.lifecycle.closed_at_unix = (state == RequestState::Closed).then_some(2);
        request.lifecycle.merged_at_unix = (state == RequestState::Merged).then_some(2);
        for actor in [
            RepositoryActor::Owner,
            RepositoryActor::Member,
            RepositoryActor::Public,
        ] {
            let mut access = RepositoryAccess::anonymous(&crate::views::Views::builtin());
            access.actor = actor;
            let permissions = request_policy(
                &request,
                RequestViewer::new(access, Some("author"), false),
                &crate::views::Views::builtin(),
            )
            .permissions;
            assert!(permissions.can_reply_to_discussion);
            assert_eq!(
                permissions.can_wait_after_reply,
                actor != RepositoryActor::Public && state == RequestState::Open
            );
        }
    }
}

fn attention(request: &Request, state: RequestAttentionState) -> RequestAttention {
    RequestAttention {
        request_id: request.id.clone(),
        user_id: "maintainer".into(),
        state,
        reason: RequestAttentionReason::Waiting,
        through_activity_version: request.activity_version,
        snoozed_until_unix: None,
        updated_at_unix: 1,
        revision: 1,
    }
}
