use super::requests::{
    fixtures::{access, agent, open_request, views_with_agent},
    *,
};
use crate::{
    repository::access::{RepositoryAccess, RepositoryActor},
    views::{ViewId, Views},
};

fn agent_request() -> Request {
    let mut request = open_request();
    request.view = agent();
    request.author_role = RequestActorRole::Member;
    request
}

fn policy(
    request: &Request,
    access: RepositoryAccess,
    user_id: Option<&str>,
) -> RequestPolicyDecision {
    request_policy(
        request,
        RequestViewer::new(access, user_id, false),
        &views_with_agent(),
    )
}

#[test]
fn agent_requests_are_visible_only_to_members_who_read_the_agent_view() {
    let request = agent_request();
    for (access, user_id) in [
        (
            RepositoryAccess::anonymous(&crate::views::Views::builtin()),
            None,
        ),
        (
            RepositoryAccess::anonymous(&crate::views::Views::builtin()),
            Some("visitor"),
        ),
        (
            access(RepositoryActor::Member, ViewId::public(), true),
            Some("public-member"),
        ),
    ] {
        let decision = policy(&request, access, user_id);
        assert!(!decision.listable);
        assert!(!decision.exact_visible);
        assert!(!decision.permissions.can_pull_branch);
        assert!(!decision.permissions.can_open_discussion);
    }
    for access in [
        access(RepositoryActor::Member, agent(), false),
        access(RepositoryActor::Member, ViewId::private(), false),
    ] {
        let decision = policy(&request, access, Some("reader"));
        assert!(decision.listable);
        assert!(decision.exact_visible);
        assert!(decision.counts_as_open);
        assert!(decision.permissions.can_push_branch);
        assert!(!decision.permissions.can_manage_invitees);
    }
}

#[test]
fn merging_needs_the_full_view_unless_the_author_may_push_through_the_request_view() {
    let request = agent_request();
    assert!(
        policy(
            &request,
            access(RepositoryActor::Member, ViewId::private(), false),
            Some("owner")
        )
        .permissions
        .can_merge
    );
    assert!(
        !policy(
            &request,
            access(RepositoryActor::Member, agent(), true),
            Some("other-agent")
        )
        .permissions
        .can_merge
    );
    assert!(
        !policy(
            &request,
            access(RepositoryActor::Member, agent(), false),
            Some("author")
        )
        .permissions
        .can_merge
    );
    assert!(
        policy(
            &request,
            access(RepositoryActor::Member, agent(), true),
            Some("author")
        )
        .permissions
        .can_merge
    );
    let mut public_request = request;
    public_request.view = ViewId::public();
    assert!(
        !policy(
            &public_request,
            access(RepositoryActor::Member, agent(), true),
            Some("author")
        )
        .permissions
        .can_merge
    );
}

#[test]
fn completed_agent_request_discussions_behave_like_the_anyone_view() {
    let mut request = agent_request();
    request = crate::requests::Request::restore(crate::requests::StoredRequest {
        lifecycle: crate::requests::RequestLifecycle {
            closed_at_unix: Some(30),
            closed_by_user_id: Some("author".into()),
            ..request.lifecycle().clone()
        },
        updated_at_unix: 30,
        ..request.stored()
    })
    .unwrap();
    let permissions = policy(
        &request,
        access(RepositoryActor::Member, agent(), false),
        Some("reader"),
    )
    .permissions;
    assert!(!permissions.can_pull_branch);
    assert!(permissions.can_open_discussion);
    assert!(permissions.can_transition_discussion);
    request.view = ViewId::private();
    let permissions = policy(
        &request,
        access(RepositoryActor::Member, ViewId::private(), false),
        Some("reader"),
    )
    .permissions;
    assert!(!permissions.can_open_discussion);
    assert!(!permissions.can_transition_discussion);
}

#[test]
fn members_list_every_view_they_read_and_the_anyone_view_by_its_participation_rule() {
    let views = views_with_agent();
    let anyone = RequestListPredicate::All(vec![
        RequestListPredicate::View(ViewId::public()),
        RequestListPredicate::Any(vec![
            RequestListPredicate::Submitted,
            RequestListPredicate::Asked,
            RequestListPredicate::Author("user"),
            RequestListPredicate::Invitee("user"),
        ]),
    ]);
    for (access, listed) in [
        (
            RepositoryAccess::anonymous(&crate::views::Views::builtin()),
            vec![],
        ),
        (
            access(RepositoryActor::Member, ViewId::public(), false),
            vec![],
        ),
        (
            access(RepositoryActor::Member, agent(), false),
            vec![agent()],
        ),
        (
            access(RepositoryActor::Member, ViewId::private(), false),
            vec![ViewId::private(), agent()],
        ),
    ] {
        let mut expected = vec![anyone.clone()];
        expected.extend(listed.into_iter().map(RequestListPredicate::View));
        assert_eq!(
            request_list_predicate(access, Some("user"), &views),
            RequestListPredicate::Any(expected)
        );
    }
    let private_only = Views::new(
        vec![crate::views::ZoneId::private()],
        vec![Views::builtin().get(&ViewId::private()).unwrap().clone()],
    )
    .unwrap();
    assert_eq!(
        request_list_predicate(
            access(RepositoryActor::Member, ViewId::private(), false),
            None,
            &private_only
        ),
        RequestListPredicate::Any(vec![RequestListPredicate::View(ViewId::private())])
    );
}

#[test]
fn overlapping_and_equal_zone_peers_never_see_each_others_requests() {
    let views = crate::views::fixtures::monorepo();
    let view = crate::views::fixtures::view;
    for (reader, request_view, visible) in [
        ("frontend-agent", "backend-agent", false),
        ("backend-agent", "frontend-agent", false),
        ("partner-a", "partner-b", false),
        ("frontend-agent", "partner-a", false),
        ("lead", "frontend-agent", true),
        ("frontend-agent", "lead", false),
        ("frontend-agent", "frontend-agent", true),
        ("partner-b", "public", true),
        ("private", "partner-a", true),
        ("lead", "private", false),
    ] {
        let viewer = RequestViewer::new(
            access(RepositoryActor::Member, view(reader), false),
            Some("reader"),
            false,
        );
        let subject = RequestChangeSubject {
            view: &view(request_view),
            author_user_id: Some("author"),
            submitted: true,
        };
        assert_eq!(
            request_change_visible(subject, &viewer, &views),
            visible,
            "{reader} reads {request_view}"
        );
    }
}

#[test]
fn mergeability_reports_ready_only_to_viewers_who_may_merge() {
    let request = agent_request();
    let views = views_with_agent();
    for (access, user_id) in [
        (
            access(RepositoryActor::Member, ViewId::private(), false),
            "owner",
        ),
        (
            access(RepositoryActor::Member, agent(), true),
            "other-agent",
        ),
        (access(RepositoryActor::Member, agent(), false), "author"),
        (access(RepositoryActor::Member, agent(), true), "author"),
    ] {
        let viewer = RequestViewer::new(access, Some(user_id), false);
        let can_merge = request_policy(&request, viewer.clone(), &views)
            .permissions
            .can_merge;
        let mergeability = request_mergeability(
            &request,
            &Default::default(),
            &viewer,
            &views,
            RequestChecksOutcome::Clear,
            crate::requests::RequestReviewsOutcome::Clear,
            crate::repository::RepoLifecycleState::Ready,
        );
        assert_eq!(
            mergeability.status == RequestMergeabilityStatus::Ready,
            can_merge,
            "{user_id}: {mergeability:?}"
        );
        assert_eq!(
            request_list_mergeability(
                crate::requests::RequestMergeSubject::new(&request, &Default::default()),
                &viewer,
                &views,
                RequestChecksOutcome::Clear,
                crate::requests::RequestReviewsOutcome::Clear,
                crate::repository::RepoLifecycleState::Ready
            ),
            mergeability
        );
    }
    let narrower = RequestViewer::new(
        access(RepositoryActor::Member, agent(), true),
        Some("other-agent"),
        false,
    );
    assert_eq!(
        request_mergeability(
            &request,
            &Default::default(),
            &narrower,
            &views,
            RequestChecksOutcome::Clear,
            crate::requests::RequestReviewsOutcome::Clear,
            crate::repository::RepoLifecycleState::Ready
        )
        .reason,
        Some("merging needs a maintainer who reads the full view")
    );
}

#[test]
fn every_full_view_maintainer_sees_exactly_the_requests_shared_across_maintainers() {
    let views = views_with_agent();
    let maintainer = access(RepositoryActor::Member, ViewId::private(), true);
    for view in [ViewId::public(), ViewId::private(), agent()] {
        for submitted in [false, true] {
            let mut request = if submitted {
                open_request()
            } else {
                super::requests::fixtures::pushed_draft(RequestActorRole::Public)
            };
            request.view = view.clone();
            assert_eq!(
                request_policy(
                    &request,
                    RequestViewer::new(maintainer.clone(), Some("maintainer"), false),
                    &views,
                )
                .exact_visible,
                request_visible_to_every_maintainer(&view, submitted, &views),
                "{view} submitted={submitted}"
            );
        }
    }
}

#[test]
fn branch_mutable_lifecycles_match_requests_any_actor_can_edit() {
    let views = views_with_agent();
    for view in [ViewId::public(), ViewId::private(), agent()] {
        for submitted in [false, true] {
            for closed in [false, true] {
                for merged in [false, true] {
                    let open = open_request();
                    let Ok(request) =
                        crate::requests::Request::restore(crate::requests::StoredRequest {
                            view: view.clone(),
                            lifecycle: crate::requests::RequestLifecycle {
                                submitted_at_unix: submitted.then_some(open.created_at_unix),
                                closed_at_unix: closed.then_some(30),
                                merged_at_unix: merged.then_some(30),
                                merged_head_oid: merged
                                    .then(|| open.change().unwrap().head_oid.clone()),
                                merged_main_oid: merged.then(|| "main-after".to_string()),
                                ..open.lifecycle().clone()
                            },
                            updated_at_unix: 30,
                            ..open.stored()
                        })
                    else {
                        assert!(
                            (closed && merged) || (!submitted && (closed || merged)),
                            "{view} submitted={submitted} closed={closed} merged={merged}"
                        );
                        continue;
                    };
                    let editable = [
                        RequestViewer::new(
                            RepositoryAccess::anonymous(&crate::views::Views::builtin()),
                            Some("author"),
                            false,
                        ),
                        RequestViewer::new(
                            RepositoryAccess::anonymous(&crate::views::Views::builtin()),
                            Some("invitee"),
                            true,
                        ),
                        RequestViewer::new(
                            access(RepositoryActor::Member, ViewId::private(), false),
                            Some("maintainer"),
                            false,
                        ),
                    ]
                    .into_iter()
                    .any(|viewer| request_policy(&request, viewer, &views).branch_mutable);
                    assert_eq!(
                        editable,
                        REQUEST_BRANCH_MUTABLE_STATES.contains(&request.state()),
                        "{view} submitted={submitted} closed={closed} merged={merged}"
                    );
                }
            }
        }
    }
}
