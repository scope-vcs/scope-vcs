use super::requests::{
    fixtures::{access, agent, open_request, views_with_agent},
    *,
};
use crate::{
    repository::access::{RepositoryAccess, RepositoryActor},
    views::ViewId,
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
