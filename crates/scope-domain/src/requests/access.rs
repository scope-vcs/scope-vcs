use super::merge_gate::{RequestMergeSubject, RequestMergeability, evaluate_request_merge};
use super::{
    Request, RequestActorRole, RequestReviewsOutcome, RequestState, checks::RequestChecksOutcome,
    ensure_request_reopen_allowed, lifecycle::ensure_request_close_allowed,
};
use crate::repository::access::{RepositoryAccess, RepositoryActor};
use crate::views::{ViewId, Views};

pub const REQUEST_BRANCH_MUTABLE_STATES: [RequestState; 3] =
    [RequestState::Asked, RequestState::Draft, RequestState::Open];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestViewer<'a> {
    pub access: RepositoryAccess,
    pub user_id: Option<&'a str>,
    pub is_invitee: bool,
}

impl<'a> RequestViewer<'a> {
    pub fn new(access: RepositoryAccess, user_id: Option<&'a str>, is_invitee: bool) -> Self {
        Self {
            access,
            user_id,
            is_invitee: user_id.is_some() && is_invitee,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RequestActor<'a> {
    pub access: &'a RepositoryAccess,
    pub is_invitee: bool,
    pub views: &'a Views,
}

impl RequestActor<'_> {
    pub fn policy(self, request: &Request, user_id: &str) -> RequestPolicyDecision {
        request_policy(
            request,
            RequestViewer::new(self.access.clone(), Some(user_id), self.is_invitee),
            self.views,
        )
    }

    pub fn permissions(self, request: &Request, user_id: &str) -> RequestPermissions {
        self.policy(request, user_id).permissions
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestPermissions {
    pub can_open_discussion: bool,
    pub can_reply_to_discussion: bool,
    pub can_wait_after_reply: bool,
    pub can_comment_on_change: bool,
    pub can_transition_discussion: bool,
    pub can_edit_identity: bool,
    pub can_edit_links: bool,
    pub can_read_change: bool,
    pub can_pull_branch: bool,
    pub can_push_branch: bool,
    pub can_submit: bool,
    pub can_start_work: bool,
    pub can_release_work: bool,
    pub can_attach_change: bool,
    pub can_manage_invitees: bool,
    pub can_leave_request: bool,
    pub can_close: bool,
    pub can_reopen: bool,
    pub can_merge: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestPolicyDecision {
    pub listable: bool,
    pub exact_visible: bool,
    pub change_visible: bool,
    pub discussion_visible: bool,
    pub invitees_visible: bool,
    pub activity_stream_visible: bool,
    pub branch_mutable: bool,
    pub counts_as_open: bool,
    pub permissions: RequestPermissions,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestListPredicate<'a> {
    All(Vec<RequestListPredicate<'a>>),
    Any(Vec<RequestListPredicate<'a>>),
    View(ViewId),
    Submitted,
    Unsubmitted,
    Asked,
    Closed,
    Author(&'a str),
    Invitee(&'a str),
}

pub fn request_list_predicate<'a>(
    access: RepositoryAccess,
    viewer_user_id: Option<&'a str>,
    views: &Views,
) -> RequestListPredicate<'a> {
    readable_requests(access, viewer_user_id, views, true)
}

pub fn request_change_predicate<'a>(
    access: RepositoryAccess,
    viewer_user_id: Option<&'a str>,
    views: &Views,
) -> RequestListPredicate<'a> {
    readable_requests(access, viewer_user_id, views, false)
}

fn readable_requests<'a>(
    access: RepositoryAccess,
    viewer_user_id: Option<&'a str>,
    views: &Views,
    asks_are_public: bool,
) -> RequestListPredicate<'a> {
    let anyone = views.anyone();
    let mut visible = Vec::new();
    if let Some(anyone) = anyone {
        let mut anyone_access = vec![RequestListPredicate::Submitted];
        if asks_are_public {
            anyone_access.push(RequestListPredicate::Asked);
        }
        if let Some(viewer_user_id) = viewer_user_id {
            anyone_access.push(RequestListPredicate::Author(viewer_user_id));
            anyone_access.push(RequestListPredicate::Invitee(viewer_user_id));
        }
        visible.push(RequestListPredicate::All(vec![
            RequestListPredicate::View(anyone.clone()),
            RequestListPredicate::Any(anyone_access),
        ]));
    }
    if access.is_maintainer() {
        visible.extend(
            views
                .readable_views(access.view.as_ref())
                .into_iter()
                .filter(|view| Some(*view) != anyone)
                .map(|view| RequestListPredicate::View(view.clone())),
        );
    }
    RequestListPredicate::Any(visible)
}

impl RequestListPredicate<'_> {
    pub(super) fn matches(&self, request: &Request, viewer_is_invitee: bool) -> bool {
        match self {
            Self::All(predicates) => predicates
                .iter()
                .all(|predicate| predicate.matches(request, viewer_is_invitee)),
            Self::Any(predicates) => predicates
                .iter()
                .any(|predicate| predicate.matches(request, viewer_is_invitee)),
            Self::View(view) => request.view == *view,
            Self::Submitted => request.is_submitted(),
            Self::Unsubmitted => request.state().is_unsubmitted(),

            Self::Asked => request.ask.is_some(),
            Self::Closed => request.state() == RequestState::Closed,
            Self::Author(viewer_user_id) => request.is_author(viewer_user_id),
            Self::Invitee(_) => viewer_is_invitee,
        }
    }
}

pub fn request_actor_role(access: RepositoryAccess) -> RequestActorRole {
    match access.actor {
        RepositoryActor::Owner => RequestActorRole::Owner,
        RepositoryActor::Member => RequestActorRole::Member,
        RepositoryActor::Public => RequestActorRole::Public,
    }
}

pub fn request_visible_to_every_maintainer(view: &ViewId, submitted: bool, views: &Views) -> bool {
    views.get(view).is_some() && (submitted || views.anyone() != Some(view))
}

#[derive(Clone, Copy, Debug)]
pub struct RequestChangeSubject<'a> {
    pub view: &'a ViewId,
    pub author_user_id: Option<&'a str>,
    pub submitted: bool,
}

pub fn request_change_visible(
    subject: RequestChangeSubject<'_>,
    viewer: &RequestViewer<'_>,
    views: &Views,
) -> bool {
    if views.anyone() == Some(subject.view) {
        let author = viewer.user_id.is_some() && viewer.user_id == subject.author_user_id;
        subject.submitted || author || viewer.is_invitee
    } else {
        viewer.access.is_maintainer()
            && views.get(subject.view).is_some()
            && viewer
                .access
                .reader_view()
                .is_some_and(|reader| views.may_read_view(reader, subject.view))
    }
}

pub fn request_policy(
    request: &Request,
    viewer: RequestViewer<'_>,
    views: &Views,
) -> RequestPolicyDecision {
    let maintainer = viewer.access.is_maintainer();
    let authenticated = viewer.user_id.is_some();
    let author = viewer
        .user_id
        .is_some_and(|user_id| request.is_author(user_id));
    let invitee = viewer.is_invitee;
    let anyone_view = views.anyone() == Some(&request.view);
    let full_view = &request.view == views.full();
    let reads_request_view =
        views.get(&request.view).is_some() && viewer.access.can_read_view(views, &request.view);
    let merges_into_canonical_main = request_merger(
        &viewer,
        request.author_user_id.as_deref(),
        &request.view,
        views,
    );
    let submitted = request.is_submitted();
    let terminal = request.is_terminal();
    let open = request.state() == RequestState::Open;
    let has_branch = request.branch_name().is_some();
    let unassigned = request.author_user_id.is_none();
    let may_work = maintainer && reads_request_view;

    let change_visible = request_change_visible(
        RequestChangeSubject {
            view: &request.view,
            author_user_id: request.author_user_id.as_deref(),
            submitted,
        },
        &viewer,
        views,
    );
    let asked_draft_anyone_reads = anyone_view && request.ask.is_some() && !submitted;
    let exact_visible = change_visible || asked_draft_anyone_reads;
    let listable = request_list_predicate(viewer.access.clone(), viewer.user_id, views)
        .matches(request, viewer.is_invitee);
    let branch_actor = author || (anyone_view && invitee) || (maintainer && reads_request_view);
    let branch_mutable = change_visible && branch_actor && !terminal && has_branch;
    let workable = exact_visible && request.ask.is_some() && !terminal;
    let discussion_visible = exact_visible;
    let activity_stream_visible = discussion_visible && listable;
    let can_discuss =
        discussion_visible && authenticated && (!full_view || (maintainer && !terminal));

    let permissions = RequestPermissions {
        can_open_discussion: can_discuss,
        can_reply_to_discussion: can_discuss,
        can_wait_after_reply: can_discuss && maintainer && open,
        can_comment_on_change: can_discuss && change_visible && !asked_draft_anyone_reads,
        can_transition_discussion: discussion_visible && authenticated && (!full_view || !terminal),
        can_edit_identity: exact_visible && !terminal && (author || maintainer),
        can_edit_links: exact_visible && (author || maintainer),
        can_read_change: change_visible && !request.awaits_change(),
        can_pull_branch: change_visible && request.state().advertised_in_git() && has_branch,
        can_push_branch: branch_mutable,
        can_submit: exact_visible && !submitted && !terminal && author && !request.awaits_change(),
        can_start_work: workable && request.awaits_change() && unassigned && may_work,
        can_release_work: workable
            && request.awaits_change()
            && !unassigned
            && (author || maintainer),
        can_attach_change: workable
            && request.awaits_change()
            && (author || (unassigned && may_work)),
        can_manage_invitees: change_visible && anyone_view && !terminal && (author || maintainer),
        can_leave_request: exact_visible && anyone_view && invitee && !terminal,
        can_close: exact_visible
            && viewer.user_id.is_some_and(|user_id| {
                ensure_request_close_allowed(request, user_id, maintainer).is_ok()
            }),
        can_reopen: exact_visible
            && viewer.user_id.is_some_and(|user_id| {
                ensure_request_reopen_allowed(request, user_id, maintainer).is_ok()
            }),
        can_merge: exact_visible && merges_into_canonical_main && open,
    };

    RequestPolicyDecision {
        listable,
        exact_visible,
        change_visible,
        discussion_visible,
        invitees_visible: anyone_view && change_visible,
        activity_stream_visible,
        branch_mutable,
        counts_as_open: open && exact_visible,
        permissions,
    }
}

pub(super) fn request_merger(
    viewer: &RequestViewer<'_>,
    author_user_id: Option<&str>,
    request_view: &ViewId,
    views: &Views,
) -> bool {
    let author = viewer.user_id.is_some() && viewer.user_id == author_user_id;
    viewer.access.is_maintainer()
        && (viewer.access.reads_full_view(views)
            || (author
                && viewer.access.can_push
                && viewer.access.reader_view() == Some(request_view)))
}

pub fn request_list_mergeability(
    subject: RequestMergeSubject<'_>,
    viewer: &RequestViewer<'_>,
    views: &Views,
    checks: RequestChecksOutcome,
    reviews: RequestReviewsOutcome,
    repository_lifecycle: crate::repository::RepoLifecycleState,
) -> RequestMergeability {
    evaluate_request_merge(
        repository_lifecycle,
        subject,
        viewer,
        views,
        checks,
        reviews,
    )
}

pub fn request_mergeability(
    request: &Request,
    view_mains: &super::RequestViewMains,
    viewer: &RequestViewer<'_>,
    views: &Views,
    checks: RequestChecksOutcome,
    reviews: RequestReviewsOutcome,
    repository_lifecycle: crate::repository::RepoLifecycleState,
) -> RequestMergeability {
    request_list_mergeability(
        RequestMergeSubject::new(request, view_mains),
        viewer,
        views,
        checks,
        reviews,
        repository_lifecycle,
    )
}
