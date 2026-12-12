use super::*;
use reqwest::Method;

#[derive(Clone, Copy)]
pub(crate) struct RequestTarget<'a> {
    pub api: ApiSession<'a>,
    pub owner: &'a str,
    pub repo: &'a str,
    pub request_id: &'a str,
}

pub(crate) fn request_named(
    api: ApiSession<'_>,
    owner: &str,
    repo: &str,
    name: &str,
) -> anyhow::Result<Option<RequestListItemResponse>> {
    let page: RequestListResponse = execute(
        api.request(Method::GET, routes::repo_requests(owner, repo))
            .query(&[("name", name)]),
        format!("find request {name} in {owner}/{repo}"),
    )?;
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
    execute(
        api.request(Method::GET, routes::repo_request_queue(owner, repo))
            .query(&query),
        format!("load the request queue for {owner}/{repo}"),
    )
}

pub(crate) fn start_request(
    api: ApiSession<'_>,
    owner: &str,
    repo: &str,
    request: StartRequestRequest,
) -> anyhow::Result<RequestMutationResponse> {
    execute(
        api.request(Method::POST, routes::repo_requests(owner, repo))
            .json(&request),
        format!("start request for {owner}/{repo}"),
    )
}

pub(crate) fn create_request_ask(
    api: ApiSession<'_>,
    owner: &str,
    repo: &str,
    ask: &CreateRequestAskRequest,
) -> anyhow::Result<RequestMutationResponse> {
    execute(
        api.request(Method::POST, routes::repo_request_asks(owner, repo))
            .json(ask),
        format!("ask for a change in {owner}/{repo}"),
    )
}

impl<'a> RequestTarget<'a> {
    pub(super) fn route(
        self,
        method: Method,
        path: fn(&str, &str, &str) -> String,
    ) -> AuthenticatedRequest<'a> {
        self.api
            .request(method, path(self.owner, self.repo, self.request_id))
    }

    pub(super) fn execute<R: DeserializeOwned>(
        self,
        request: AuthenticatedRequest<'_>,
        action: &str,
    ) -> anyhow::Result<R> {
        execute(
            request,
            format!(
                "{action} {} for {}/{}",
                self.request_id, self.owner, self.repo
            ),
        )
    }

    pub(crate) fn attention(
        self,
        action: &RequestAttentionActionRequest,
    ) -> anyhow::Result<RequestAttentionMutationResponse> {
        execute(
            self.route(Method::PUT, routes::repo_request_attention)
                .json(action),
            format!(
                "change attention for request {} in {}/{}",
                self.request_id, self.owner, self.repo
            ),
        )
    }

    pub(crate) fn detail(self) -> anyhow::Result<RequestDetailResponse> {
        self.execute(
            self.route(Method::GET, routes::repo_request),
            "load request",
        )
    }

    pub(crate) fn revisions(
        self,
        revision: Option<&str>,
        commit: Option<&str>,
        comparison: Option<&str>,
    ) -> anyhow::Result<RequestRevisionListResponse> {
        let mut request = self.route(Method::GET, routes::repo_request_revisions);
        for (key, value) in [
            ("comparison", comparison),
            ("revision", revision),
            ("commit", commit),
        ] {
            if let Some(value) = value {
                request = request.query(&[(key, value)]);
            }
        }
        self.execute(request, "inspect request revisions")
    }

    pub(crate) fn file_diff(
        self,
        revision: &str,
        commit: Option<&str>,
        comparison: &str,
        path: &str,
    ) -> anyhow::Result<ReviewFileDiffResponse> {
        let route = match commit {
            Some(commit) => routes::repo_request_revision_commit_file_diff(
                self.owner,
                self.repo,
                self.request_id,
                revision,
                commit,
            ),
            None => routes::repo_request_revision_file_diff(
                self.owner,
                self.repo,
                self.request_id,
                revision,
            ),
        };
        self.execute(
            self.api
                .request(Method::GET, route)
                .query(&[("path", path), ("comparison", comparison)]),
            "inspect request file diff",
        )
    }

    pub(crate) fn checks(self) -> anyhow::Result<RequestChecksResponse> {
        self.execute(
            self.route(Method::GET, routes::repo_request_checks),
            "load request CI",
        )
    }

    pub(crate) fn approve_checks(
        self,
        expected_head_oid: GitOid,
    ) -> anyhow::Result<RequestChecksResponse> {
        self.execute(
            self.route(Method::POST, routes::repo_request_checks_approve)
                .json(&ApproveRequestChecksRequest { expected_head_oid }),
            "allow request CI",
        )
    }

    pub(crate) fn close(self, query: CloseRequestQuery) -> anyhow::Result<RequestCloseResponse> {
        self.execute(
            self.route(Method::DELETE, routes::repo_request)
                .query(&query),
            "close request",
        )
    }

    pub(crate) fn attach_change(self, name: String) -> anyhow::Result<RequestMutationResponse> {
        self.execute(
            self.route(Method::POST, routes::repo_request_change)
                .json(&AttachRequestChangeRequest { name }),
            "add a change to request",
        )
    }

    pub(crate) fn submit(self) -> anyhow::Result<RequestMutationResponse> {
        self.execute(
            self.route(Method::POST, routes::repo_request_submit)
                .json(&SubmitRequestRequest {}),
            "submit request",
        )
    }

    pub(crate) fn reopen(self) -> anyhow::Result<RequestMutationResponse> {
        self.execute(
            self.route(Method::POST, routes::repo_request_reopen),
            "reopen request",
        )
    }

    pub(crate) fn merge(
        self,
        expected_head_oid: GitOid,
    ) -> anyhow::Result<RequestMutationResponse> {
        self.execute(
            self.route(Method::POST, routes::repo_request_merge)
                .json(&MergeRequestRequest { expected_head_oid }),
            "merge request",
        )
    }

    pub(crate) fn auto_merge(self) -> anyhow::Result<RequestAutoMergeResponse> {
        execute(
            self.route(Method::GET, routes::repo_request_auto_merge),
            format!(
                "load automatic merge status for request {} in {}/{}",
                self.request_id, self.owner, self.repo
            ),
        )
    }

    pub(crate) fn authorize_auto_merge(
        self,
        expected_revision_id: String,
        expected_head_oid: GitOid,
    ) -> anyhow::Result<RequestAutoMergeResponse> {
        execute(
            self.route(Method::POST, routes::repo_request_auto_merge)
                .json(&AuthorizeRequestAutoMergeRequest {
                    expected_revision_id,
                    expected_head_oid,
                }),
            format!(
                "authorize automatic merge for request {} in {}/{}",
                self.request_id, self.owner, self.repo
            ),
        )
    }

    pub(crate) fn cancel_auto_merge(
        self,
        expected_intent_id: String,
    ) -> anyhow::Result<RequestAutoMergeResponse> {
        execute(
            self.route(Method::DELETE, routes::repo_request_auto_merge)
                .json(&CancelRequestAutoMergeRequest { expected_intent_id }),
            format!(
                "cancel automatic merge for request {} in {}/{}",
                self.request_id, self.owner, self.repo
            ),
        )
    }

    pub(crate) fn rate(self, score: u8, reason: String) -> anyhow::Result<RequestRatingResponse> {
        self.execute(
            self.route(Method::POST, routes::repo_request_ratings)
                .json(&CreateRequestRatingRequest { score, reason }),
            "rate request participant",
        )
    }

    pub(crate) fn edit_identity(
        self,
        edit: EditRequestIdentityRequest,
    ) -> anyhow::Result<RequestMutationResponse> {
        self.execute(
            self.route(Method::PATCH, routes::repo_request).json(&edit),
            "edit request identity",
        )
    }

    pub(crate) fn edit_links(
        self,
        links: EditRequestLinksRequest,
    ) -> anyhow::Result<RequestDetailResponse> {
        execute(
            self.route(Method::POST, routes::repo_request_links)
                .json(&links),
            format!(
                "edit what request {} resolves for {}/{}",
                self.request_id, self.owner, self.repo
            ),
        )
    }

    pub(crate) fn invite(self, handle: String) -> anyhow::Result<RequestInviteeMutationResponse> {
        self.execute(
            self.route(Method::PUT, routes::repo_request_invitees)
                .json(&AddRequestInviteeRequest { handle }),
            "invite request collaborator",
        )
    }

    pub(crate) fn uninvite(self, handle: String) -> anyhow::Result<RequestInviteeMutationResponse> {
        self.execute(
            self.route(Method::DELETE, routes::repo_request_invitees)
                .json(&RemoveRequestInviteeRequest { handle }),
            "remove request invitee",
        )
    }

    pub(crate) fn leave(self) -> anyhow::Result<LeaveRequestResponse> {
        self.execute(
            self.route(Method::DELETE, routes::repo_request_invitees_me),
            "leave request",
        )
    }

    fn action(self, method: Method, action: &str) -> AuthenticatedRequest<'a> {
        self.api.request(
            method,
            routes::repo_request_action(self.owner, self.repo, self.request_id, action),
        )
    }

    pub(crate) fn activity(self, after: u64) -> anyhow::Result<RequestActivityPageResponse> {
        self.execute(
            self.action(Method::GET, "activity")
                .query(&[("after", after), ("limit", 100)]),
            "load request activity",
        )
    }

    pub(crate) fn discussions(
        self,
        cursor: Option<&str>,
    ) -> anyhow::Result<RequestDiscussionPageResponse> {
        let mut request = self
            .action(Method::GET, "timeline")
            .query(&[("limit", 100)]);
        if let Some(cursor) = cursor {
            request = request.query(&[("cursor", cursor)]);
        }
        self.execute(request, "list request discussions")
    }

    pub(crate) fn start_discussion(
        self,
        discussion: CreateRequestDiscussionRequest,
    ) -> anyhow::Result<RequestDiscussionMutationResponse> {
        self.execute(
            self.action(Method::POST, "timeline").json(&discussion),
            "create request discussion",
        )
    }

    fn discussion_action(self, discussion_id: &str, action: &str) -> AuthenticatedRequest<'a> {
        self.api.request(
            Method::POST,
            routes::repo_request_discussion_action(
                self.owner,
                self.repo,
                self.request_id,
                discussion_id,
                action,
            ),
        )
    }

    pub(crate) fn reply(
        self,
        discussion_id: &str,
        reopen: bool,
        reply: CreateRequestDiscussionReplyRequest,
    ) -> anyhow::Result<RequestDiscussionReplyMutationResponse> {
        let (action, context) = if reopen {
            ("reopen-and-reply", "reopen request discussion")
        } else {
            ("replies", "reply to request discussion")
        };
        self.execute(
            self.discussion_action(discussion_id, action).json(&reply),
            context,
        )
    }

    pub(crate) fn resolve_discussion(
        self,
        discussion_id: &str,
    ) -> anyhow::Result<RequestDiscussionMutationResponse> {
        self.execute(
            self.discussion_action(discussion_id, "resolve"),
            "resolve request discussion",
        )
    }
}
