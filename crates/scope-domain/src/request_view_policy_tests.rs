use super::requests::{
    fixtures::{access, agent, open_request, views_with_agent},
    *,
};
use crate::{
    repository::{
        RepoLifecycleState,
        access::{RepositoryAccess, RepositoryActor},
    },
    views::{ViewId, Views},
};

fn member(view: ViewId, can_push: bool) -> RepositoryAccess {
    access(RepositoryActor::Member, view, can_push)
}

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

fn can_merge(request: &Request, access: RepositoryAccess, user_id: &str) -> bool {
    policy(request, access, Some(user_id)).permissions.can_merge
}

fn mergeability(request: &Request, viewer: &RequestViewer, views: &Views) -> RequestMergeability {
    request_list_mergeability(
        RequestMergeSubject::new(request, &Default::default()),
        viewer,
        views,
        RequestChecksOutcome::Clear,
        RequestReviewsOutcome::Clear,
        RepoLifecycleState::Ready,
    )
}

#[test]
fn agent_requests_are_visible_only_to_members_who_read_the_agent_view() {
    let request = agent_request();
    for (access, user_id) in [
        (RepositoryAccess::anonymous(&Views::builtin()), None),
        (
            RepositoryAccess::anonymous(&Views::builtin()),
            Some("visitor"),
        ),
        (member(ViewId::public(), true), Some("public-member")),
    ] {
        let decision = policy(&request, access, user_id);
        assert!(!decision.listable);
        assert!(!decision.exact_visible);
        assert!(!decision.permissions.can_pull_branch);
        assert!(!decision.permissions.can_open_discussion);
    }
    for access in [member(agent(), false), member(ViewId::private(), false)] {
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
    for (access, user_id, expected) in [
        (member(ViewId::private(), false), "owner", true),
        (member(agent(), true), "other-agent", false),
        (member(agent(), false), "author", false),
        (member(agent(), true), "author", true),
    ] {
        assert_eq!(can_merge(&request, access, user_id), expected, "{user_id}");
    }
    let mut public_request = request;
    public_request.view = ViewId::public();
    assert!(!can_merge(&public_request, member(agent(), true), "author"));
}

#[test]
fn mergeability_reports_ready_only_to_viewers_who_may_merge() {
    let request = agent_request();
    let views = views_with_agent();
    for (access, user_id) in [
        (member(ViewId::private(), false), "owner"),
        (member(agent(), true), "other-agent"),
        (member(agent(), false), "author"),
        (member(agent(), true), "author"),
    ] {
        let viewer = RequestViewer::new(access, Some(user_id), false);
        let can_merge = request_policy(&request, viewer.clone(), &views)
            .permissions
            .can_merge;
        let mergeability = mergeability(&request, &viewer, &views);
        assert_eq!(
            mergeability.status == RequestMergeabilityStatus::Ready,
            can_merge,
            "{user_id}: {mergeability:?}"
        );
        assert_eq!(
            request_list_mergeability(
                RequestMergeSubject::new(&request, &Default::default()),
                &viewer,
                &views,
                RequestChecksOutcome::Clear,
                RequestReviewsOutcome::Clear,
                RepoLifecycleState::Ready
            ),
            mergeability
        );
    }
    let narrower = RequestViewer::new(member(agent(), true), Some("other-agent"), false);
    assert_eq!(
        mergeability(&request, &narrower, &views).reason,
        Some("merging needs a maintainer who reads the full view")
    );
}

#[test]
fn every_full_view_maintainer_sees_exactly_the_requests_shared_across_maintainers() {
    let views = views_with_agent();
    let maintainer = member(ViewId::private(), true);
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
