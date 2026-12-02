use super::*;
use crate::requests::{
    RecordRequestRevisionInput, RequestActorRole, RequestCheckContext, RequestRevisionGitFacts,
    fixtures::open_request, record_request_revision,
};

fn parent() -> Request {
    let mut request = open_request();
    request.id = "parent".into();
    request.view = ViewId::private();
    request.author_role = RequestActorRole::Owner;
    request.change_mut().unwrap().head_oid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into();
    request.change_mut().unwrap().pushed_at_unix = Some(1);
    request
}

fn revision(parent: &Request) -> RequestRevision {
    RequestRevision {
        base_version: 1,
        id: "parent-revision".into(),
        request_id: parent.id.clone(),
        position: 2,
        actor_user_id: Some("author".into()),
        old_head_oid: "old".into(),
        new_head_oid: parent.change().unwrap().head_oid.clone(),
        base: parent.change().unwrap().base.clone(),
        main_ancestor_oid: parent.change().unwrap().main_ancestor_oid.clone(),
        rewrote_history: false,
        created_at_unix: parent.updated_at_unix,
    }
}

fn child(parent: &Request) -> Request {
    let mut child = parent.clone();
    child.id = "child".into();
    child.change_mut().unwrap().base = RequestBase::Request {
        request_id: parent.id.clone(),
        revision_id: "parent-revision".into(),
        head_oid: parent.change().unwrap().head_oid.clone(),
    };
    child.change_mut().unwrap().stack_depth = 2;
    child.change_mut().unwrap().stack_status = RequestStackStatus::WaitingForParent;
    child.change_mut().unwrap().head_oid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into();
    child.change_mut().unwrap().pushed_at_unix = Some(1);
    child
}

fn publication_input(request: &Request) -> RecordRequestRevisionInput {
    RecordRequestRevisionInput {
        new_base: None,
        new_base_stack_depth: None,
        request_id: request.id.clone(),
        actor_user_id: "author".into(),
        expected_old_head_oid: Some(request.change().unwrap().head_oid.clone()),
        new_head_oid: request.change().unwrap().head_oid.clone(),
        git_facts: RequestRevisionGitFacts {
            contains_old_head: true,
            contained_main_oid: Some(request.change().unwrap().main_ancestor_oid.clone()),
            contained_main_descends_from_base: true,
        },
        event_id: "publication".into(),
        body: None,
        now_unix: request.updated_at_unix + 1,
    }
}

#[test]
fn parent_pin_rejects_wrong_revision_view_cycles_and_overdepth() {
    let parent = parent();
    let child = child(&parent);
    let mut revision = revision(&parent);
    assert_eq!(
        validate_request_stack_base(
            &child.id,
            &child.repo_id,
            &child.view,
            &child.change().unwrap().base,
            std::slice::from_ref(&parent),
            Some(&revision)
        )
        .unwrap(),
        2
    );
    for view in [ViewId::public(), crate::requests::fixtures::agent()] {
        let mut same_view_parent = parent.clone();
        same_view_parent.view = view.clone();
        assert_eq!(
            validate_request_stack_base(
                &child.id,
                &child.repo_id,
                &view,
                &child.change().unwrap().base,
                std::slice::from_ref(&same_view_parent),
                Some(&revision)
            )
            .unwrap(),
            2
        );
        assert!(
            validate_request_stack_base(
                &child.id,
                &child.repo_id,
                &child.view,
                &child.change().unwrap().base,
                std::slice::from_ref(&same_view_parent),
                Some(&revision)
            )
            .is_err()
        );
    }
    revision.id = "stale-revision".into();
    assert!(
        validate_request_stack_base(
            &child.id,
            &child.repo_id,
            &child.view,
            &child.change().unwrap().base,
            std::slice::from_ref(&parent),
            Some(&revision)
        )
        .is_err()
    );
    revision.id = "parent-revision".into();
    assert!(
        validate_request_stack_base(
            &child.id,
            &child.repo_id,
            &ViewId::public(),
            &child.change().unwrap().base,
            std::slice::from_ref(&parent),
            Some(&revision)
        )
        .is_err()
    );
    let mut cycle = parent.clone();
    cycle.change_mut().unwrap().base = RequestBase::Request {
        request_id: child.id.clone(),
        revision_id: "child-revision".into(),
        head_oid: child.change().unwrap().head_oid.clone(),
    };
    assert!(
        validate_request_stack_base(
            &child.id,
            &child.repo_id,
            &child.view,
            &child.change().unwrap().base,
            &[cycle, child.clone()],
            Some(&revision)
        )
        .is_err()
    );
    let ancestry = |count: usize| {
        (0..count)
            .map(|index| {
                let mut ancestor = parent.clone();
                ancestor.id = if index == 0 {
                    parent.id.clone()
                } else {
                    format!("ancestor-{index}")
                };
                ancestor.change_mut().unwrap().stack_depth = (count - index) as u32;
                if index + 1 < count {
                    ancestor.change_mut().unwrap().base = RequestBase::Request {
                        request_id: format!("ancestor-{}", index + 1),
                        revision_id: "saved-ancestor-revision".into(),
                        head_oid: parent.change().unwrap().head_oid.clone(),
                    };
                    ancestor.change_mut().unwrap().stack_status =
                        RequestStackStatus::WaitingForParent;
                }
                ancestor
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        validate_request_stack_base(
            &child.id,
            &child.repo_id,
            &child.view,
            &child.change().unwrap().base,
            &ancestry(32),
            Some(&revision)
        )
        .unwrap(),
        33
    );
    assert!(
        validate_request_stack_base(
            &child.id,
            &child.repo_id,
            &child.view,
            &child.change().unwrap().base,
            &ancestry(33),
            Some(&revision)
        )
        .is_err()
    );
}

#[test]
fn extension_keeps_review_pin_but_rewrite_and_close_block() {
    let mut parent = parent();
    let child = child(&parent);
    let mut facts = RequestParentGitFacts {
        parent_contains_pin: true,
        ancestor_blocked: false,
        integration_conflict: false,
    };
    assert_eq!(
        classify_request_stack(&child.change().unwrap().base, Some(&parent), facts).unwrap(),
        RequestStackStatus::WaitingForParent
    );
    parent.change_mut().unwrap().head_oid = "extended".into();
    assert_eq!(
        classify_request_stack(&child.change().unwrap().base, Some(&parent), facts).unwrap(),
        RequestStackStatus::ParentExtended
    );
    facts.parent_contains_pin = false;
    assert_eq!(
        classify_request_stack(&child.change().unwrap().base, Some(&parent), facts).unwrap(),
        RequestStackStatus::ParentRewritten
    );
    parent.lifecycle.closed_at_unix = Some(parent.updated_at_unix);
    assert_eq!(
        classify_request_stack(&child.change().unwrap().base, Some(&parent), facts).unwrap(),
        RequestStackStatus::ParentClosed
    );
}

#[test]
fn containing_landing_preserves_child_evidence_and_separate_main_ancestor() {
    let mut parent = parent();
    let child = child(&parent);
    let mut saved = revision(&child);
    saved.id = "child-revision".into();
    let original_context = RequestCheckContext::for_revision(&child, &saved).unwrap();
    parent.lifecycle.merged_at_unix = Some(parent.updated_at_unix);
    parent.lifecycle.merged_head_oid = Some("extended-parent".into());
    parent.lifecycle.merged_main_oid = Some("landed-main".into());
    let input = RetargetRequestAfterParentMergeInput {
        parent_head_oid: "extended-parent".into(),
        event_id: "retarget".into(),
        now_unix: child.updated_at_unix + 1,
        parent_contains_pin: true,
        main_contains_pin: true,
        accepted_view_main_oid: None,
        contained_main_oid: Some("unproven-main".into()),
        contained_main_descends_from_ancestor: false,
    };
    let mut mismatched = input.clone();
    mismatched.parent_head_oid = "other-parent-head".into();
    assert!(
        retarget_request_after_parent_merge(
            child.clone(),
            &parent,
            mismatched,
            &crate::views::Views::builtin()
        )
        .is_err()
    );
    let result = retarget_request_after_parent_merge(
        child.clone(),
        &parent,
        input.clone(),
        &crate::views::Views::builtin(),
    )
    .unwrap();
    assert_eq!(
        result.request.change().unwrap().base.review_base_oid(),
        child.change().unwrap().base.review_base_oid()
    );
    assert_eq!(
        result.request.change().unwrap().head_oid,
        child.change().unwrap().head_oid
    );
    assert_eq!(
        result.request.change().unwrap().main_ancestor_oid,
        child.change().unwrap().main_ancestor_oid
    );
    assert_eq!(
        result.request.change().unwrap().pushed_at_unix,
        child.change().unwrap().pushed_at_unix
    );
    assert_eq!(
        result.request.change().unwrap().base_version,
        child.change().unwrap().base_version + 1
    );
    assert_eq!(
        result.request.change().unwrap().stack_status,
        RequestStackStatus::Main
    );
    let rebound = RequestCheckContext::for_revision(&result.request, &saved).unwrap();
    assert_eq!(rebound.revision_id, original_context.revision_id);
    assert_eq!(rebound.review_base_oid, original_context.review_base_oid);
    assert!(!original_context.matches_request(&result.request));
    assert!(result.effects.preserve_auto_merge_intent);

    let squashed = retarget_request_after_parent_merge(
        child.clone(),
        &parent,
        RetargetRequestAfterParentMergeInput {
            main_contains_pin: false,
            ..input
        },
        &crate::views::Views::builtin(),
    )
    .unwrap();
    assert_eq!(
        squashed.request.change().unwrap().stack_status,
        RequestStackStatus::NeedsMainUpdate
    );
    assert_eq!(
        squashed.request.change().unwrap().base,
        RequestBase::Main {
            review_base_oid: child.change().unwrap().base.review_base_oid().to_string()
        }
    );
    assert_eq!(squashed.request.change().unwrap().stack_depth, 1);
    assert!(!squashed.effects.preserve_auto_merge_intent);
}

#[test]
fn ordinary_child_push_retains_pin_and_explicit_repin_records_same_head() {
    let parent = parent();
    let child = child(&parent);
    let mut input = publication_input(&child);
    input.git_facts.contained_main_oid = Some("new-main".into());
    let push = record_request_revision(
        child.clone(),
        crate::requests::fixtures::owner_actor(),
        false,
        input.clone(),
    )
    .unwrap();
    assert_eq!(
        push.request.change().unwrap().base,
        child.change().unwrap().base
    );
    assert_eq!(push.request.change().unwrap().main_ancestor_oid, "new-main");
    let new_base = RequestBase::Request {
        request_id: parent.id,
        revision_id: "new-parent-revision".into(),
        head_oid: "new-parent-head".into(),
    };
    let repin = record_request_revision(
        child.clone(),
        crate::requests::fixtures::owner_actor(),
        false,
        RecordRequestRevisionInput {
            new_base: Some(new_base.clone()),
            new_base_stack_depth: Some(2),
            ..input
        },
    )
    .unwrap();
    assert_eq!(repin.revision.base, new_base);
    assert_eq!(
        repin.revision.new_head_oid,
        child.change().unwrap().head_oid
    );
    assert_eq!(
        repin.request.change().unwrap().base_version,
        child.change().unwrap().base_version + 1
    );
    assert_eq!(
        repin.revision.base_version,
        child.change().unwrap().base_version + 1
    );
    assert_eq!(
        push.revision.base_version,
        child.change().unwrap().base_version
    );
}

#[test]
fn parent_refresh_preserves_extensions_and_emits_hard_block_effects() {
    let mut parent = parent();
    let child = child(&parent);
    let clean = RequestParentGitFacts {
        parent_contains_pin: true,
        ancestor_blocked: false,
        integration_conflict: false,
    };
    let unchanged = refresh_request_stack(
        child.clone(),
        Some(&parent),
        clean,
        child.updated_at_unix + 10,
    )
    .unwrap();
    assert_eq!(unchanged.request.updated_at_unix, child.updated_at_unix);
    assert!(!unchanged.effects.reactivate_attention);
    parent.change_mut().unwrap().head_oid = "extension".into();
    let extension = refresh_request_stack(
        child.clone(),
        Some(&parent),
        clean,
        child.updated_at_unix + 10,
    )
    .unwrap();
    assert_eq!(
        extension.request.change().unwrap().stack_status,
        RequestStackStatus::ParentExtended
    );
    assert_eq!(
        extension.request.change().unwrap().base,
        child.change().unwrap().base
    );
    assert_eq!(extension.effects.stop_auto_merge, None);
    assert!(!extension.effects.reactivate_attention);
    for (facts, expected, stop_reason) in [
        (
            RequestParentGitFacts {
                parent_contains_pin: false,
                ..clean
            },
            RequestStackStatus::ParentRewritten,
            crate::requests::RequestAutoMergeStopReason::ParentRewritten,
        ),
        (
            RequestParentGitFacts {
                ancestor_blocked: true,
                ..clean
            },
            RequestStackStatus::AncestorBlocked,
            crate::requests::RequestAutoMergeStopReason::AncestorBlocked,
        ),
        (
            RequestParentGitFacts {
                integration_conflict: true,
                ..clean
            },
            RequestStackStatus::IntegrationConflict,
            crate::requests::RequestAutoMergeStopReason::MergeConflict,
        ),
    ] {
        let blocked = refresh_request_stack(
            extension.request.clone(),
            Some(&parent),
            facts,
            child.updated_at_unix + 20,
        )
        .unwrap();
        assert_eq!(blocked.request.change().unwrap().stack_status, expected);
        assert_eq!(blocked.effects.stop_auto_merge, Some(stop_reason));
        assert!(blocked.effects.reactivate_attention);
        assert_eq!(
            blocked.request.activity_version,
            extension.request.activity_version + 1
        );
        let blocked_activity_version = blocked.request.activity_version;
        let repaired = refresh_request_stack(
            blocked.request,
            Some(&parent),
            clean,
            child.updated_at_unix + 30,
        )
        .unwrap();
        assert_eq!(repaired.effects.stop_auto_merge, None);
        assert!(!repaired.effects.reactivate_attention);
        assert_eq!(repaired.request.activity_version, blocked_activity_version);
    }
    parent.change_mut().unwrap().stack_depth = 2;
    let deeper = refresh_request_stack(
        extension.request.clone(),
        Some(&parent),
        clean,
        child.updated_at_unix + 35,
    )
    .unwrap();
    assert_eq!(deeper.request.change().unwrap().stack_depth, 3);
    assert!(!deeper.effects.reactivate_attention);
    assert_eq!(
        deeper.request.activity_version,
        extension.request.activity_version
    );
    parent.lifecycle.closed_at_unix = Some(parent.updated_at_unix);
    let closed = refresh_request_stack(
        child.clone(),
        Some(&parent),
        clean,
        child.updated_at_unix + 40,
    )
    .unwrap();
    assert_eq!(
        closed.request.change().unwrap().stack_status,
        RequestStackStatus::ParentClosed
    );
    assert_eq!(
        closed.effects.stop_auto_merge,
        Some(crate::requests::RequestAutoMergeStopReason::ParentClosed)
    );
    assert!(closed.effects.reactivate_attention);
    parent.change_mut().unwrap().stack_depth = REQUEST_STACK_MAX_DEPTH;
    assert!(
        refresh_request_stack(child, Some(&parent), clean, parent.updated_at_unix + 40).is_err()
    );
}

#[test]
fn integration_conflict_preserves_review_evidence_until_a_changed_publication() {
    let request = parent();
    let mut public = request.clone();
    public.view = ViewId::public();
    let public_conflict = mark_request_integration_conflict(
        public.clone(),
        &public.change().unwrap().head_oid,
        public.change().unwrap().base_version,
        public.updated_at_unix + 1,
    )
    .unwrap();
    assert_eq!(
        public_conflict.request.change().unwrap().stack_status,
        RequestStackStatus::IntegrationConflict
    );
    assert_eq!(
        public_conflict.request.change().unwrap().head_oid,
        public.change().unwrap().head_oid
    );
    assert_eq!(
        public_conflict.effects.stop_auto_merge,
        Some(crate::requests::RequestAutoMergeStopReason::MergeConflict)
    );
    assert!(public_conflict.effects.reactivate_attention);
    let original = revision(&request);
    let marked = mark_request_integration_conflict(
        request.clone(),
        &request.change().unwrap().head_oid,
        request.change().unwrap().base_version,
        request.updated_at_unix + 1,
    )
    .unwrap();
    assert_eq!(
        marked.request.change().unwrap().stack_status,
        RequestStackStatus::IntegrationConflict
    );
    assert_eq!(
        marked.request.change().unwrap().base,
        request.change().unwrap().base
    );
    assert_eq!(
        marked.request.change().unwrap().head_oid,
        request.change().unwrap().head_oid
    );
    assert_eq!(
        marked.request.change().unwrap().pushed_at_unix,
        request.change().unwrap().pushed_at_unix
    );
    assert_eq!(
        marked.request.change().unwrap().base_version,
        original.base_version
    );
    assert_eq!(
        marked.effects.stop_auto_merge,
        Some(crate::requests::RequestAutoMergeStopReason::MergeConflict)
    );
    assert!(marked.effects.reactivate_attention);
    assert_eq!(
        marked.request.activity_version,
        request.activity_version + 1
    );
    assert!(
        mark_request_integration_conflict(
            request.clone(),
            "stale",
            request.change().unwrap().base_version,
            request.updated_at_unix + 1,
        )
        .is_err()
    );
    assert!(
        mark_request_integration_conflict(
            request.clone(),
            &request.change().unwrap().head_oid,
            request.change().unwrap().base_version + 1,
            request.updated_at_unix + 1,
        )
        .is_err()
    );
    let input = publication_input(&marked.request);
    let unchanged = record_request_revision(
        marked.request.clone(),
        crate::requests::fixtures::owner_actor(),
        false,
        input.clone(),
    )
    .unwrap();
    assert_eq!(
        unchanged.request.change().unwrap().stack_status,
        RequestStackStatus::IntegrationConflict
    );
    let new_head = "cccccccccccccccccccccccccccccccccccccccc";
    let repaired = record_request_revision(
        marked.request,
        crate::requests::fixtures::owner_actor(),
        false,
        RecordRequestRevisionInput {
            new_base: None,
            new_base_stack_depth: None,
            new_head_oid: new_head.into(),

            ..input
        },
    )
    .unwrap();
    assert_eq!(
        repaired.request.change().unwrap().stack_status,
        RequestStackStatus::Main
    );
    assert_eq!(repaired.revision.new_head_oid, new_head);
}

mod base_selection;

#[test]
fn restricted_parent_landing_requires_current_view_main_and_preserves_saved_layer() {
    for view in [ViewId::public(), crate::requests::fixtures::agent()] {
        for parent_extended in [false, true] {
            for (contained_main, monotonic, expected_status) in [
                (Some("accepted-view-main"), true, RequestStackStatus::Main),
                (
                    Some("older-view-main"),
                    true,
                    RequestStackStatus::NeedsMainUpdate,
                ),
                (None, true, RequestStackStatus::NeedsMainUpdate),
                (
                    Some("accepted-view-main"),
                    false,
                    RequestStackStatus::NeedsMainUpdate,
                ),
            ] {
                let mut parent = parent();
                parent.view = view.clone();
                let child = child(&parent);
                let saved = revision(&child);
                let original_context = RequestCheckContext::for_revision(&child, &saved).unwrap();
                let landed_head = if parent_extended {
                    "extended-parent"
                } else {
                    &parent.change().unwrap().head_oid
                }
                .to_string();
                parent.lifecycle.merged_at_unix = Some(parent.updated_at_unix);
                parent.lifecycle.merged_head_oid = Some(landed_head.clone());
                parent.lifecycle.merged_main_oid = Some("private-landed-main".into());
                let input = RetargetRequestAfterParentMergeInput {
                    parent_head_oid: landed_head,
                    event_id: "retarget-restricted".into(),
                    now_unix: child.updated_at_unix + 1,
                    parent_contains_pin: true,
                    main_contains_pin: true,
                    accepted_view_main_oid: Some("accepted-view-main".into()),
                    contained_main_oid: contained_main.map(str::to_string),
                    contained_main_descends_from_ancestor: monotonic,
                };
                let result = retarget_request_after_parent_merge(
                    child.clone(),
                    &parent,
                    input.clone(),
                    &crate::views::Views::builtin(),
                )
                .unwrap();
                assert_eq!(
                    result.request.change().unwrap().stack_status,
                    expected_status
                );
                assert_eq!(result.request.change().unwrap().stack_depth, 1);
                assert_eq!(
                    result.request.change().unwrap().base.review_base_oid(),
                    child.change().unwrap().base.review_base_oid()
                );
                assert_eq!(
                    result.request.change().unwrap().head_oid,
                    child.change().unwrap().head_oid
                );
                assert_eq!(
                    result.request.change().unwrap().pushed_at_unix,
                    child.change().unwrap().pushed_at_unix
                );
                assert_eq!(
                    result.request.change().unwrap().base_version,
                    child.change().unwrap().base_version + 1
                );
                assert_eq!(result.request.activity_version, child.activity_version + 1);
                assert_eq!(
                    result.effects.preserve_auto_merge_intent,
                    expected_status == RequestStackStatus::Main
                );
                assert!(result.effects.rebind_check_context);
                let rebound = RequestCheckContext::for_revision(&result.request, &saved).unwrap();
                assert_eq!(rebound.revision_id, saved.id);
                assert_eq!(rebound.review_base_oid, original_context.review_base_oid);
                assert_eq!(
                    result.request.change().unwrap().main_ancestor_oid,
                    if monotonic {
                        contained_main.unwrap_or(&child.change().unwrap().main_ancestor_oid)
                    } else {
                        &child.change().unwrap().main_ancestor_oid
                    }
                );
                assert_eq!(
                    retarget_request_after_parent_merge(
                        child,
                        &parent,
                        RetargetRequestAfterParentMergeInput {
                            accepted_view_main_oid: None,
                            ..input
                        },
                        &crate::views::Views::builtin()
                    )
                    .unwrap_err()
                    .message,
                    "restricted child retarget requires accepted view main"
                );
            }
        }
    }
}

#[test]
fn main_update_block_survives_unchanged_publication_and_clears_on_repaired_head() {
    for view in [ViewId::public(), crate::requests::fixtures::agent()] {
        let mut request = parent();
        request.view = view;
        request.change_mut().unwrap().stack_status = RequestStackStatus::NeedsMainUpdate;
        let input = publication_input(&request);
        let unchanged = record_request_revision(
            request.clone(),
            crate::requests::fixtures::owner_actor(),
            false,
            input.clone(),
        )
        .unwrap();
        assert_eq!(
            unchanged.request.change().unwrap().stack_status,
            RequestStackStatus::NeedsMainUpdate
        );
        let repaired = record_request_revision(
            request,
            crate::requests::fixtures::owner_actor(),
            false,
            RecordRequestRevisionInput {
                new_head_oid: "repaired-head".into(),
                git_facts: RequestRevisionGitFacts {
                    contains_old_head: true,
                    contained_main_oid: Some("accepted-view-main".into()),
                    contained_main_descends_from_base: true,
                },
                ..input
            },
        )
        .unwrap();
        assert_eq!(
            repaired.request.change().unwrap().stack_status,
            RequestStackStatus::Main
        );
        assert_eq!(
            repaired.request.change().unwrap().main_ancestor_oid,
            "accepted-view-main"
        );
        assert_eq!(
            repaired.request.change().unwrap().base.review_base_oid(),
            "accepted-view-main"
        );
        assert_eq!(repaired.request.change().unwrap().head_oid, "repaired-head");
        assert_eq!(repaired.revision.new_head_oid, "repaired-head");
    }
}
