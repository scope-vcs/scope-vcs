use super::git_oid_response;
use crate::error::ApiError;
use scope_api_contract::{
    RequestActorSummaryResponse, RequestAskOriginResponse, RequestAskResponse,
    RequestAuthorRatingResponse, RequestAuthorRecordResponse, RequestChangeResponse,
    RequestDiffStatResponse, RequestEventResponse, RequestInviteeResponse, RequestListItemResponse,
    RequestMainConflictsResponse, RequestMergeabilityResponse, RequestPermissionsResponse,
    RequestSummaryResponse,
};
use scope_domain::{
    requests::{
        AuthorRecord, DiffStat, Request, RequestAsk, RequestAskOrigin, RequestChange,
        RequestChecksOutcome, RequestEvent, RequestMainCheck, RequestMergeSubject,
        RequestMergeability, RequestViewMains, RequestViewer, request_list_mergeability,
        request_policy,
    },
    views::Views,
};
use scope_postgres::db::RequestListRow;

fn request_summary_response(
    request: Request,
    invitees: Vec<RequestInviteeResponse>,
    permissions: RequestPermissionsResponse,
    mergeability: RequestMergeabilityResponse,
    reads_full_view: bool,
    change_visible: bool,
) -> Result<RequestSummaryResponse, crate::error::ApiError> {
    let state = request.state();
    let handle = request.handle();
    let lifecycle = request.lifecycle().clone();
    let ask = request
        .ask
        .map(|ask| request_ask_response(ask, &request.title));
    Ok(RequestSummaryResponse {
        id: request.id,
        handle,
        title: request.title,
        description_markdown: request.description_markdown,
        ask,
        change: request
            .change
            .map(|change| request_change_response(change, change_visible))
            .transpose()?,
        author_user_id: request.author_user_id,
        author_role: request.author_role.into(),
        view: request.view.into(),
        state: state.into(),
        activity_version: request.activity_version,
        submitted_at_unix: lifecycle.submitted_at_unix,
        closed_at_unix: lifecycle.closed_at_unix,
        closed_by_user_id: lifecycle.closed_by_user_id,
        close_reason: lifecycle.close_reason.map(Into::into),
        merged_at_unix: lifecycle.merged_at_unix,
        merged_by_user_id: lifecycle.merged_by_user_id,
        merged_head_oid: lifecycle
            .merged_head_oid
            .map(super::git_oid_response)
            .transpose()?,
        merged_main_oid: if reads_full_view {
            lifecycle
                .merged_main_oid
                .map(git_oid_response)
                .transpose()?
        } else {
            None
        },
        created_at_unix: request.created_at_unix,
        updated_at_unix: request.updated_at_unix,
        invitees,
        permissions,
        mergeability,
    })
}

fn request_ask_response(ask: RequestAsk, title: &str) -> RequestAskResponse {
    RequestAskResponse {
        handle: ask.handle(),
        suggested_branch_name: ask.suggested_branch_name(title),
        number: ask.number,
        origin: request_ask_origin_response(ask.origin),
        text_markdown: ask.text_markdown,
        asked_at_unix: ask.asked_at_unix,
    }
}

pub(crate) fn request_ask_origin_response(origin: RequestAskOrigin) -> RequestAskOriginResponse {
    match origin {
        RequestAskOrigin::Native { .. } => RequestAskOriginResponse::Native,
        RequestAskOrigin::GitHubIssue {
            github_issue_number,
            source_url,
            ..
        } => RequestAskOriginResponse::GitHubIssue {
            github_issue_number,
            source_url,
        },
    }
}

fn request_change_response(
    change: RequestChange,
    change_visible: bool,
) -> Result<RequestChangeResponse, ApiError> {
    Ok(RequestChangeResponse {
        branch_name: change.branch_name,
        base: request_base_response(change.base)?,
        base_version: change.base_version,
        stack_status: change.stack_status.into(),
        stack_depth: change.stack_depth,
        main_ancestor_oid: git_oid_response(change.main_ancestor_oid)?,
        head_oid: git_oid_response(change.head_oid)?,
        pushed_at_unix: change_visible.then_some(change.pushed_at_unix).flatten(),
    })
}

pub(crate) fn optional_git_oid_response(
    oid: Option<&str>,
) -> Result<Option<scope_api_contract::GitOid>, ApiError> {
    oid.map(|oid| git_oid_response(oid.to_string())).transpose()
}

pub(crate) fn request_list_row_subject<'a>(
    request: &'a RequestListRow,
    view_mains: &RequestViewMains,
) -> RequestMergeSubject<'a> {
    RequestMergeSubject {
        author_user_id: request.author_user_id.as_deref(),
        view: &request.view,
        state: request.state,
        has_pushed_head: request.has_pushed_head,
        awaits_change: request.awaits_change,
        stack_status: request.change.as_ref().map(|change| {
            view_mains.stack_status(
                &request.view,
                &change.main_ancestor_oid,
                change.stack_status,
                request.awaits_change,
            )
        }),
        main_unchecked: false,
    }
}

#[derive(Clone, Copy)]
pub(crate) struct RequestMains<'a> {
    pub(crate) viewer_main_oid: Option<&'a str>,
    pub(crate) view_mains: &'a RequestViewMains,
    pub(crate) check: &'a RequestMainCheck,
}

impl RequestMains<'_> {
    fn viewer_main_oid_response(self) -> Result<Option<scope_api_contract::GitOid>, ApiError> {
        self.viewer_main_oid
            .map(|oid| git_oid_response(oid.to_string()))
            .transpose()
    }

    pub(crate) fn mergeability_response(
        self,
        decision: RequestMergeability,
        request_head_oid: Option<&str>,
    ) -> Result<RequestMergeabilityResponse, ApiError> {
        Ok(RequestMergeabilityResponse {
            status: decision.status.into(),
            current_main_oid: self.viewer_main_oid_response()?,
            request_head_oid: optional_git_oid_response(request_head_oid)?,
            reason: decision.reason.map(str::to_string),
            conflicts: self
                .check
                .conflicts()
                .map(|conflicts| RequestMainConflictsResponse {
                    paths: conflicts.paths.clone(),
                    total: u32::try_from(conflicts.total).unwrap_or(u32::MAX),
                }),
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) struct RequestGateOutcomes {
    pub(crate) checks: RequestChecksOutcome,
    pub(crate) reviews: scope_domain::requests::RequestReviewsOutcome,
}

pub(crate) struct RequestListItemFacts {
    pub(crate) outcomes: RequestGateOutcomes,
    pub(crate) parent: Option<scope_domain::requests::RequestStackParent>,
    pub(crate) diff_stat: Option<DiffStat>,
}

pub(crate) fn request_list_item_response(
    request: RequestListRow,
    viewer: &RequestViewer<'_>,
    views: &Views,
    mains: RequestMains<'_>,
    repository_lifecycle: scope_domain::repository::RepoLifecycleState,
    facts: RequestListItemFacts,
) -> Result<RequestListItemResponse, crate::error::ApiError> {
    let decision = request_list_mergeability(
        request_list_row_subject(&request, mains.view_mains).checked_against(mains.check),
        viewer,
        views,
        facts.outcomes.checks,
        facts.outcomes.reviews,
        repository_lifecycle,
    );
    let mergeability = mains.mergeability_response(
        decision,
        request
            .change
            .as_ref()
            .map(|change| change.head_oid.as_str()),
    )?;
    Ok(RequestListItemResponse {
        diff_stat: facts
            .diff_stat
            .filter(|_| request.viewer_reads_change)
            .map(diff_stat_response),
        stack_parent: facts
            .parent
            .map(request_stack_parent_response)
            .transpose()?,
        id: request.id,
        handle: request.handle,
        title: request.title,
        author_user_id: request.author_user_id,
        author_role: request.author_role.into(),
        view: request.view.into(),
        change: request
            .change
            .map(|change| request_change_response(change, request.viewer_reads_change))
            .transpose()?,
        state: request.state.into(),
        submitted_at_unix: request.submitted_at_unix,
        updated_at_unix: request.updated_at_unix,
        mergeability,
    })
}

pub(crate) fn diff_stat_response(stat: DiffStat) -> RequestDiffStatResponse {
    RequestDiffStatResponse {
        additions: stat.additions,
        deletions: stat.deletions,
        changed_files: stat.changed_files,
    }
}

pub(crate) fn request_event_response(
    event: RequestEvent,
    actor: Option<RequestActorSummaryResponse>,
    access: &scope_domain::repository::access::RepositoryAccess,
    views: &Views,
) -> Result<RequestEventResponse, ApiError> {
    let mut payload: scope_api_contract::RequestEventPayload =
        event.payload.try_into().map_err(ApiError::internal)?;
    if !access.reads_full_view(views) {
        match &mut payload {
            scope_api_contract::RequestEventPayload::BaseRetargeted { main_oid, .. }
            | scope_api_contract::RequestEventPayload::Merged { main_oid, .. }
            | scope_api_contract::RequestEventPayload::AutoMergeFulfilled { main_oid, .. } => {
                *main_oid = None;
            }
            scope_api_contract::RequestEventPayload::Started { .. }
            | scope_api_contract::RequestEventPayload::Submitted { .. }
            | scope_api_contract::RequestEventPayload::RevisionPushed { .. }
            | scope_api_contract::RequestEventPayload::Closed { .. }
            | scope_api_contract::RequestEventPayload::Reopened { .. }
            | scope_api_contract::RequestEventPayload::IdentityEdited { .. }
            | scope_api_contract::RequestEventPayload::WorkStarted {}
            | scope_api_contract::RequestEventPayload::WorkReleased {}
            | scope_api_contract::RequestEventPayload::ChangeAttached { .. }
            | scope_api_contract::RequestEventPayload::DiscussionResolved { .. }
            | scope_api_contract::RequestEventPayload::DiscussionReopened { .. }
            | scope_api_contract::RequestEventPayload::AutoMergeEnabled { .. }
            | scope_api_contract::RequestEventPayload::AutoMergeCancelled { .. }
            | scope_api_contract::RequestEventPayload::AutoMergeStopped { .. } => {}
        }
    }
    Ok(RequestEventResponse {
        id: event.id,
        position: event.position,
        actor,
        kind: event.kind.into(),
        payload,
        created_at_unix: event.created_at_unix,
    })
}

pub(crate) fn request_response(
    request: Request,
    viewer: RequestViewer<'_>,
    views: &Views,
    mains: RequestMains<'_>,
    invitees: Vec<RequestInviteeResponse>,
    outcomes: RequestGateOutcomes,
    repository_lifecycle: scope_domain::repository::RepoLifecycleState,
) -> Result<RequestSummaryResponse, ApiError> {
    let policy = request_policy(&request, viewer.clone(), views);
    let request = if policy.change_visible {
        request
    } else {
        request.with_change_hidden()
    };
    let can_view_activity = policy.activity_stream_visible;
    let decision = policy.permissions;
    let permissions = RequestPermissionsResponse {
        can_view_activity,
        can_open_discussion: decision.can_open_discussion,
        can_reply_to_discussion: decision.can_reply_to_discussion,
        can_wait_after_reply: decision.can_wait_after_reply,
        can_comment_on_change: decision.can_comment_on_change,
        can_edit_identity: decision.can_edit_identity,
        can_read_change: decision.can_read_change,
        can_pull_branch: decision.can_pull_branch,
        can_push_branch: decision.can_push_branch,
        can_submit: decision.can_submit,
        can_start_work: decision.can_start_work,
        can_release_work: decision.can_release_work,
        can_attach_change: decision.can_attach_change,
        can_manage_invitees: decision.can_manage_invitees,
        can_leave_request: decision.can_leave_request,
        can_close: decision.can_close,
        can_reopen: decision.can_reopen,
        can_merge: decision.can_merge,
    };
    let decision = request_list_mergeability(
        RequestMergeSubject::new(&request, mains.view_mains).checked_against(mains.check),
        &viewer,
        views,
        outcomes.checks,
        outcomes.reviews,
        repository_lifecycle,
    );
    let mergeability = mains.mergeability_response(decision, request.head_oid())?;
    request_summary_response(
        request,
        invitees,
        permissions,
        mergeability,
        viewer.access.reads_full_view(views),
        policy.change_visible,
    )
}

pub(crate) fn request_base_response(
    base: scope_domain::requests::RequestBase,
) -> Result<scope_api_contract::RequestBase, ApiError> {
    base.try_into()
        .map_err(|error| ApiError::internal_message(format!("persisted {error}")))
}

pub(crate) fn request_stack_node_response(
    node: scope_domain::requests::RequestStackNode,
) -> Result<scope_api_contract::RequestStackNodeResponse, ApiError> {
    Ok(scope_api_contract::RequestStackNodeResponse {
        id: node.id,
        handle: node.handle,
        title: node.title,
        state: node.state.into(),
        stack_status: node.stack_status.into(),
        stack_depth: node.stack_depth,
        head_oid: git_oid_response(node.head_oid)?,
        current_revision_id: node.current_revision_id,
    })
}

pub(crate) fn request_stack_parent_response(
    parent: scope_domain::requests::RequestStackParent,
) -> Result<scope_api_contract::RequestStackParentResponse, ApiError> {
    Ok(match parent {
        scope_domain::requests::RequestStackParent::Available { request } => {
            scope_api_contract::RequestStackParentResponse::Available {
                request: request_stack_node_response(request)?,
            }
        }
        scope_domain::requests::RequestStackParent::Unavailable => {
            scope_api_contract::RequestStackParentResponse::Unavailable
        }
    })
}

pub(crate) fn request_children_page_response(
    page: &scope_postgres::db::RequestChildrenPage,
) -> Result<scope_api_contract::RequestChildrenPageResponse, ApiError> {
    Ok(scope_api_contract::RequestChildrenPageResponse {
        requests: page
            .requests
            .iter()
            .cloned()
            .map(request_stack_node_response)
            .collect::<Result<_, _>>()?,
        next_cursor: page.next_cursor.clone(),
    })
}

pub(crate) fn author_record_response(record: AuthorRecord) -> RequestAuthorRecordResponse {
    match record {
        AuthorRecord::FirstRequest => RequestAuthorRecordResponse::FirstRequest,
        AuthorRecord::History(history) => RequestAuthorRecordResponse::History {
            merged: history.merged,
            closed: history.closed,
            withdrawn: history.withdrawn,
            other_open: history.other_open,
            rating: history.rating.map(|rating| RequestAuthorRatingResponse {
                score_sum: rating.score_sum,
                count: rating.count,
            }),
        },
    }
}

#[cfg(test)]
mod privacy_tests;
