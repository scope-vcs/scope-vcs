use crate::api::{
    LeaveRequestResponse, RepoSummaryResponse, RequestActivityPageResponse,
    RequestAttentionMutationResponse, RequestCloseResponse, RequestDiscussionReplyResponse,
    RequestDiscussionSummaryResponse, RequestInviteeMutationResponse, RequestMutationResponse,
    RequestRatingResponse, RequestSummaryResponse,
};
use serde::Serialize;

pub struct RequestCommandOutcome {
    command: &'static str,
    result: RequestCommandResult,
    human_lines: Vec<String>,
}

impl RequestCommandOutcome {
    pub(super) fn new(
        command: &'static str,
        result: RequestCommandResult,
        human_lines: Vec<String>,
    ) -> Self {
        Self {
            command,
            result,
            human_lines,
        }
    }

    pub fn render(self) -> anyhow::Result<()> {
        crate::execution::emit(self.command, &self.result, self.human_lines)
    }
}

#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum RequestCommandResult {
    Started(StartResult),
    Checkout(CheckoutResult),
    Restack(RestackResult),
    Diff(DiffResult),
    Checks(ChecksResult),
    Detail(Box<DetailResult>),
    List(ListResult),
    Mutation(MutationResult),
    AutoMerge(RepoResponse<crate::api::RequestAutoMergeResponse>),
    Invitee(RepoResponse<RequestInviteeMutationResponse>),
    Leave(TargetResponse<LeaveRequestResponse>),
    Close(TargetResponse<RequestCloseResponse>),
    Discussion(DiscussionResult),
    DiscussionReply(DiscussionReplyResult),
    DiscussionList(DiscussionListResult),
    Rating(TargetResponse<RequestRatingResponse>),
    Attention(TargetResponse<RequestAttentionMutationResponse>),
    NativeRevision(NativeRevisionResult),
}

#[derive(Serialize)]
pub(super) struct NativeRevisionResult {
    pub(super) repository: String,
    pub(super) request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) request: Option<RequestSummaryResponse>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) revision: Option<scope_vcs::NativeRequestRevisionResponse>,
}

#[derive(Serialize)]
pub(super) struct StartResult {
    pub(super) repo: RepoSummaryResponse,
    pub(super) request: RequestSummaryResponse,
    pub(super) branch: String,
    pub(super) base_oid: String,
    pub(super) remote: String,
}

#[derive(Serialize)]
pub(super) struct DetailResult {
    pub(super) repo: RepoSummaryResponse,
    #[serde(flatten)]
    pub(super) detail: scope_api_contract::RequestDetailResponse,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) activity: Option<RequestActivityPageResponse>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) auto_merge: Option<crate::api::RequestAutoMergeResponse>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) review_bots: Option<Vec<crate::api::RequestReviewBotResponse>>,
}

#[derive(Serialize)]
pub(super) struct ListResult {
    pub(super) repo: RepoSummaryResponse,
    pub(super) requests: Vec<super::queue::QueueRow>,
}

#[derive(Serialize)]
pub(super) struct RepoResponse<T> {
    pub(super) repo: RepoSummaryResponse,
    pub(super) response: T,
}

#[derive(Serialize)]
pub(super) struct TargetResponse<T> {
    pub(super) repo: RepoSummaryResponse,
    pub(super) request_id: String,
    pub(super) response: T,
}

#[derive(Serialize)]
pub(super) struct DiscussionResult {
    pub(super) repo: RepoSummaryResponse,
    pub(super) request_id: String,
    pub(super) discussion: RequestDiscussionSummaryResponse,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) attachments: Vec<scope_api_contract::attachments::RequestAttachmentResponse>,
}

#[derive(Serialize)]
pub(super) struct DiscussionListResult {
    pub(super) repo: RepoSummaryResponse,
    pub(super) request_id: String,
    pub(super) discussions: Vec<RequestDiscussionSummaryResponse>,
}

#[derive(Serialize)]
pub(super) struct DiscussionReplyResult {
    pub(super) repo: RepoSummaryResponse,
    pub(super) request_id: String,
    pub(super) discussion: RequestDiscussionSummaryResponse,
    pub(super) reply: RequestDiscussionReplyResponse,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) attachments: Vec<scope_api_contract::attachments::RequestAttachmentResponse>,
}

#[derive(Serialize)]
pub(super) struct MutationResult {
    pub(super) repo: RepoSummaryResponse,
    pub(super) response: RequestMutationResponse,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) attachments: Vec<scope_api_contract::attachments::RequestAttachmentResponse>,
}

#[derive(Serialize)]
pub(super) struct CheckoutResult {
    pub(super) repo: RepoSummaryResponse,
    pub(super) request: RequestSummaryResponse,
    pub(super) branch: String,
    pub(super) head_oid: String,
}

#[derive(Serialize)]
pub(super) struct DiffResult {
    pub(super) repo: RepoSummaryResponse,
    pub(super) request_id: String,
    pub(super) revisions: scope_api_contract::RequestRevisionListResponse,
    pub(super) files: Vec<InspectedFile>,
}

#[derive(Serialize)]
pub(super) struct InspectedFile {
    pub(super) commit_oid: String,
    pub(super) diff: scope_api_contract::ReviewFileDiffResponse,
}

#[derive(Serialize)]
pub(super) struct ChecksResult {
    pub(super) repo: RepoSummaryResponse,
    pub(super) checks: scope_api_contract::RequestChecksResponse,
}

#[derive(Serialize)]
pub(super) struct RestackResult {
    pub(super) request_id: String,
    pub(super) branch: String,
    pub(super) status: &'static str,
    pub(super) head_oid: String,
    pub(super) original_head_oid: String,
    pub(super) original_base: scope_api_contract::RequestBase,
    pub(super) selected_base: scope_api_contract::RequestBase,
    pub(super) backup_ref: String,
    pub(super) remote: String,
}
