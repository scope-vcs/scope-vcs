use super::*;
use crate::api::ApiSession;

#[derive(Clone, Copy)]
pub(crate) struct RequestTarget<'a> {
    pub owner: &'a str,
    pub repo: &'a str,
    pub request_id: &'a str,
}

impl RequestTarget<'_> {
    pub(super) fn ctx(self, verb: &str) -> String {
        format!(
            "{verb} {} for {}/{}",
            self.request_id, self.owner, self.repo
        )
    }

    fn ctx_in(self, verb: &str) -> String {
        format!(
            "{verb} for request {} in {}/{}",
            self.request_id, self.owner, self.repo
        )
    }

    pub(crate) fn route(self, route: fn(&str, &str, &str) -> String) -> String {
        route(self.owner, self.repo, self.request_id)
    }

    fn action(self, action: &str) -> String {
        routes::repo_request_action(self.owner, self.repo, self.request_id, action)
    }

    fn discussion_action(self, discussion_id: &str, action: &str) -> String {
        routes::repo_request_discussion_action(
            self.owner,
            self.repo,
            self.request_id,
            discussion_id,
            action,
        )
    }
}

pub(crate) fn request_named(
    api: ApiSession<'_>,
    owner: &str,
    repo: &str,
    name: &str,
) -> anyhow::Result<Option<RequestListItemResponse>> {
    let page: RequestListResponse = api
        .get(routes::repo_requests(owner, repo))
        .query(&[("name", name)])
        .execute(format!("find request {name} in {owner}/{repo}"))?;
    Ok(page.requests.into_iter().find(|request| {
        request
            .change
            .as_ref()
            .is_some_and(|change| change.branch_name == name)
    }))
}

#[derive(serde::Serialize)]
pub(crate) struct QueuePageQuery<'a> {
    pub section: RequestQueueSection,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<&'a str>,
    pub limit: u32,
}

pub(crate) fn request_queue_page(
    api: ApiSession<'_>,
    owner: &str,
    repo: &str,
    query: QueuePageQuery<'_>,
) -> anyhow::Result<RequestQueuePageResponse> {
    api.get(routes::repo_request_queue(owner, repo))
        .query(&query)
        .execute(format!("load the request queue for {owner}/{repo}"))
}

pub(crate) fn apply_request_attention(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    action: &RequestAttentionActionRequest,
) -> anyhow::Result<RequestAttentionMutationResponse> {
    api.put(target.route(routes::repo_request_attention))
        .json(action)
        .execute(target.ctx_in("change attention"))
}

pub(crate) fn get_request(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
) -> anyhow::Result<RequestDetailResponse> {
    api.get(target.route(routes::repo_request))
        .execute(target.ctx("load request"))
}

pub(crate) fn get_request_state(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
) -> anyhow::Result<RequestStateResponse> {
    api.get(target.route(routes::repo_request_state))
        .execute(target.ctx("load request"))
}

pub(crate) fn get_request_presentation(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
) -> anyhow::Result<RequestPresentationResponse> {
    api.get(target.route(routes::repo_request_presentation))
        .execute(target.ctx_in("load presentation"))
}

pub(crate) fn publish_request_presentation(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    body: &PublishRequestPresentation,
) -> anyhow::Result<RequestPresentationResponse> {
    api.put(target.route(routes::repo_request_presentation))
        .json(body)
        .execute(target.ctx_in("update presentation"))
}

#[derive(serde::Serialize)]
struct RevisionsQuery<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    comparison: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    commit: Option<&'a str>,
    files: RevisionFiles,
}

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RevisionFiles {
    All,
    Selected,
}

pub(crate) fn request_revisions(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    revision: Option<&str>,
    commit: Option<&str>,
    comparison: Option<&str>,
    files: RevisionFiles,
) -> anyhow::Result<RequestRevisionListResponse> {
    api.get(target.route(routes::repo_request_revisions))
        .query(&RevisionsQuery {
            comparison,
            revision,
            commit,
            files,
        })
        .execute(target.ctx("inspect request revisions"))
}

pub(crate) struct RequestFileDiffParams<'a> {
    pub target: RequestTarget<'a>,
    pub revision: &'a str,
    pub commit: Option<&'a str>,
    pub comparison: &'a str,
    pub path: &'a str,
}

pub(crate) fn request_file_diff(
    api: ApiSession<'_>,
    params: RequestFileDiffParams<'_>,
) -> anyhow::Result<ReviewFileDiffResponse> {
    let RequestTarget {
        owner,
        repo,
        request_id,
    } = params.target;
    let path = match params.commit {
        Some(commit) => routes::repo_request_revision_commit_file_diff(
            owner,
            repo,
            request_id,
            params.revision,
            commit,
        ),
        None => routes::repo_request_revision_file_diff(owner, repo, request_id, params.revision),
    };
    api.get(path)
        .query(&[("path", params.path), ("comparison", params.comparison)])
        .execute(params.target.ctx("inspect request file diff"))
}

#[derive(serde::Serialize)]
pub(crate) struct RequestFileDiffPageQuery<'a> {
    pub comparison: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<&'a str>,
}

pub(crate) fn request_file_diff_page(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    revision: &str,
    query: &RequestFileDiffPageQuery<'_>,
) -> anyhow::Result<RequestFileDiffPageResponse> {
    api.get(routes::repo_request_revision_file_diffs(
        target.owner,
        target.repo,
        target.request_id,
        revision,
    ))
    .query(query)
    .execute(target.ctx("inspect request file diffs"))
}

pub(crate) fn ask_dependencies_early(api: ApiSession<'_>, target: RequestTarget<'_>) {
    api.ask_early(target.route(routes::repo_request_dependencies));
}

pub(crate) fn request_dependencies(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
) -> anyhow::Result<RepositoryRequestDependencyDiffResponse> {
    api.get(target.route(routes::repo_request_dependencies))
        .execute(target.ctx_in("check imports"))
}

pub(crate) fn request_checks(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
) -> anyhow::Result<RequestChecksResponse> {
    api.get(target.route(routes::repo_request_checks))
        .execute(target.ctx("load request CI"))
}

pub(crate) fn approve_request_checks(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    expected_head_oid: GitOid,
) -> anyhow::Result<RequestChecksResponse> {
    api.post(target.route(routes::repo_request_checks_approve))
        .json(&ApproveRequestChecksRequest { expected_head_oid })
        .execute(target.ctx("allow request CI"))
}

pub(crate) fn close_request(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    query: CloseRequestQuery,
) -> anyhow::Result<RequestCloseResponse> {
    api.delete(target.route(routes::repo_request))
        .query(&query)
        .execute(target.ctx("close request"))
}

pub(crate) fn start_request(
    api: ApiSession<'_>,
    owner: &str,
    repo: &str,
    request: &StartRequestRequest,
) -> anyhow::Result<RequestMutationResponse> {
    api.post(routes::repo_requests(owner, repo))
        .json(request)
        .execute(format!("start request for {owner}/{repo}"))
}

pub(crate) fn create_request_ask(
    api: ApiSession<'_>,
    owner: &str,
    repo: &str,
    ask: &CreateRequestAskRequest,
) -> anyhow::Result<RequestMutationResponse> {
    api.post(routes::repo_request_asks(owner, repo))
        .json(ask)
        .execute(format!("ask for a change in {owner}/{repo}"))
}

pub(crate) fn attach_request_change(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    name: String,
) -> anyhow::Result<RequestMutationResponse> {
    api.post(target.route(routes::repo_request_change))
        .json(&AttachRequestChangeRequest { name })
        .execute(target.ctx("add a change to request"))
}

pub(crate) fn submit_request(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
) -> anyhow::Result<RequestMutationResponse> {
    api.post(target.action("submit"))
        .json(&SubmitRequestRequest {})
        .execute(target.ctx("submit request"))
}

pub(crate) fn reopen_request(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
) -> anyhow::Result<RequestMutationResponse> {
    api.post(target.route(routes::repo_request_reopen))
        .execute(target.ctx("reopen request"))
}

pub(crate) fn merge_request(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    expected_head_oid: GitOid,
    expected_alternative_revision_ids: Vec<String>,
) -> anyhow::Result<RequestMutationResponse> {
    api.post(target.action("merge"))
        .json(&MergeRequestRequest {
            expected_head_oid,
            expected_alternative_revision_ids,
        })
        .execute(target.ctx("merge request"))
}

pub(crate) fn get_request_auto_merge(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
) -> anyhow::Result<RequestAutoMergeResponse> {
    api.get(target.route(routes::repo_request_auto_merge))
        .execute(target.ctx_in("load automatic merge status"))
}

pub(crate) fn authorize_request_auto_merge(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    expected_revision_id: String,
    expected_head_oid: GitOid,
) -> anyhow::Result<RequestAutoMergeResponse> {
    api.post(target.route(routes::repo_request_auto_merge))
        .json(&AuthorizeRequestAutoMergeRequest {
            expected_revision_id,
            expected_head_oid,
        })
        .execute(target.ctx_in("authorize automatic merge"))
}

pub(crate) fn cancel_request_auto_merge(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    expected_intent_id: String,
) -> anyhow::Result<RequestAutoMergeResponse> {
    api.delete(target.route(routes::repo_request_auto_merge))
        .json(&CancelRequestAutoMergeRequest { expected_intent_id })
        .execute(target.ctx_in("cancel automatic merge"))
}

pub(crate) fn rate_request(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    score: u8,
    reason: String,
) -> anyhow::Result<RequestRatingResponse> {
    api.post(target.action("ratings"))
        .json(&CreateRequestRatingRequest { score, reason })
        .execute(target.ctx("rate request participant"))
}

pub(crate) fn edit_request_identity(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    edit: &EditRequestIdentityRequest,
) -> anyhow::Result<RequestMutationResponse> {
    api.patch(target.route(routes::repo_request))
        .json(edit)
        .execute(target.ctx("edit request identity"))
}

pub(crate) fn edit_request_links(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    links: EditRequestLinksRequest,
) -> anyhow::Result<RequestDetailResponse> {
    api.post(target.route(routes::repo_request_links))
        .json(&links)
        .execute(format!(
            "edit what request {} resolves for {}/{}",
            target.request_id, target.owner, target.repo
        ))
}

pub(crate) fn add_request_invitee(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    handle: String,
) -> anyhow::Result<RequestInviteeMutationResponse> {
    api.put(target.action("invitees"))
        .json(&AddRequestInviteeRequest { handle })
        .execute(target.ctx("invite request collaborator"))
}

pub(crate) fn remove_request_invitee(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    handle: String,
) -> anyhow::Result<RequestInviteeMutationResponse> {
    api.delete(target.action("invitees"))
        .json(&RemoveRequestInviteeRequest { handle })
        .execute(target.ctx("remove request invitee"))
}

pub(crate) fn leave_request(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
) -> anyhow::Result<LeaveRequestResponse> {
    api.delete(target.route(routes::repo_request_invitees_me))
        .execute(target.ctx("leave request"))
}

pub(crate) fn get_request_activity(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    after: u64,
    limit: u64,
) -> anyhow::Result<RequestActivityPageResponse> {
    api.get(target.action("activity"))
        .query(&[("after", after), ("limit", limit)])
        .execute(target.ctx("load request activity"))
}

pub(crate) fn list_request_discussions(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    cursor: Option<&str>,
) -> anyhow::Result<RequestDiscussionPageResponse> {
    #[derive(serde::Serialize)]
    struct Query<'a> {
        limit: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        cursor: Option<&'a str>,
    }
    api.get(target.action("timeline"))
        .query(&Query { limit: 100, cursor })
        .execute(target.ctx("list request discussions"))
}

pub(crate) fn create_request_discussion(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    discussion: &CreateRequestDiscussionRequest,
) -> anyhow::Result<RequestDiscussionMutationResponse> {
    api.post(target.action("timeline"))
        .json(discussion)
        .execute(target.ctx("create request discussion"))
}

pub(crate) fn reply_to_request_discussion(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    discussion_id: &str,
    reopen: bool,
    reply: &CreateRequestDiscussionReplyRequest,
) -> anyhow::Result<RequestDiscussionReplyMutationResponse> {
    let (action, verb) = if reopen {
        ("reopen-and-reply", "reopen request discussion")
    } else {
        ("replies", "reply to request discussion")
    };
    api.post(target.discussion_action(discussion_id, action))
        .json(reply)
        .execute(target.ctx(verb))
}

pub(crate) fn resolve_request_discussion(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    discussion_id: &str,
) -> anyhow::Result<RequestDiscussionMutationResponse> {
    api.post(target.discussion_action(discussion_id, "resolve"))
        .execute(target.ctx("resolve request discussion"))
}
