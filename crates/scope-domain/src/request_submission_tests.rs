use super::requests::*;
use crate::requests::fixtures::{
    author_actor, open_request, pushed_draft, submit_input, working_request,
};

#[test]
fn author_submits_a_pushed_draft_exactly_once() {
    let request = pushed_draft(RequestActorRole::Public);
    let submitted = submit_request(&request, author_actor(), submit_input()).unwrap();

    assert_eq!(submitted.request.state(), RequestState::Open);
    assert_eq!(submitted.request.submitted_at_unix(), Some(20));
    assert_eq!(submitted.events.len(), 1);
    assert!(matches!(
        submitted.events[0].payload,
        RequestEventPayload::Submitted { ref head_oid } if head_oid == "head"
    ));
    assert!(submit_request(&submitted.request, author_actor(), submit_input()).is_err());
}

#[test]
fn submission_requires_the_author_and_a_pushed_snapshot() {
    let mut input = submit_input();
    input.actor_user_id = "maintainer".to_string();
    assert!(
        submit_request(
            &pushed_draft(RequestActorRole::Member),
            author_actor(),
            input
        )
        .is_err()
    );

    let draft = working_request();
    assert!(submit_request(&draft, author_actor(), submit_input()).is_err());
}

#[test]
fn merge_is_maintainer_only_and_terminal() {
    let open = open_request();
    let mut denied = merge_input();
    denied.actor_is_maintainer = false;
    assert!(merge_request(&open, denied).is_err());

    assert_eq!(open.main_comparison_base(), MainComparisonBase::CurrentMain);
    let mut onto_its_own_main = merge_input();
    onto_its_own_main.merged_onto_main_oid = Some("main-after".to_string());
    assert!(merge_request(&open, onto_its_own_main).is_err());
    let mut unrecorded = merge_input();
    unrecorded.merged_onto_main_oid = None;
    assert_eq!(
        merge_request(&open, unrecorded)
            .unwrap()
            .request
            .main_comparison_base(),
        MainComparisonBase::Unrecorded
    );

    let merged = merge_request(&open, merge_input()).unwrap();
    assert_eq!(
        merged.request.main_comparison_base(),
        MainComparisonBase::LandedOnto("main-before")
    );
    assert_eq!(merged.request.state(), RequestState::Merged);
    assert_eq!(merged.request.merged_by_user_id(), Some("maintainer"));
    assert_eq!(merged.events.len(), 1);
    assert_eq!(merged.events[0].kind, RequestEventKind::Merged);
    assert!(merge_request(&merged.request, merge_input()).is_err());
}

fn merge_input() -> MergeRequestInput<'static> {
    MergeRequestInput {
        request_id: "request_1".to_string(),
        actor_user_id: "maintainer".to_string(),
        actor_is_maintainer: true,
        landing: MergeRequestLanding::NativeMerge,
        merged_head_oid: "head".to_string(),
        merged_main_oid: "main-after".to_string(),
        merged_onto_main_oid: Some("main-before".to_string()),
        merged_event_id: "event_merged".to_string(),
        now_unix: 31,
    }
}

#[test]
fn only_an_open_request_with_its_own_commits_lands_with_main() {
    let open = open_request();
    assert!(lands_with_main(&open));
    assert!(!lands_with_main(&pushed_draft(RequestActorRole::Member)));

    let mut empty = open;
    empty.change_mut().unwrap().head_oid = empty.change().unwrap().main_ancestor_oid.clone();
    assert!(!lands_with_main(&empty));
}
