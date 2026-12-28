mod visibility_requests;
pub use visibility_requests::*;
mod github;
mod repo_collaboration;
mod repo_content;
mod request_asks;
mod request_discussion_anchors;
mod request_discussion_authors;
mod request_links;
mod request_stacks;
pub use github::*;
pub use repo_collaboration::*;
pub use repo_content::*;
pub use request_asks::*;
pub use request_discussion_anchors::*;
pub use request_discussion_authors::*;
pub use request_links::*;
pub use request_stacks::*;

use crate::{
    FileChangeKind, GitOid, RepoConfig, RepoLifecycleState, RepositoryActor, RequestActorRole,
    RequestCloseReason, RequestDiscussionStatus, RequestEventKind, RequestEventPayload,
    RequestMergeabilityStatus, RequestState, SessionIdentity, VcsBackend, ViewDefinition, ViewId,
    ZoneId,
};

contract_types! {
    pub struct AccountSessionResponse {
        pub identity: Option<SessionIdentity>,
        pub user: Option<UserResponse>,
    }

    pub struct UserResponse {
        pub id: String,
        pub handle: String,
        pub email: String,
        pub email_verified: bool,
    }

    #[derive(Copy, Eq, PartialEq)]
    pub enum DeviceLoginStatus {
        Pending,
        Complete,
    }

    pub struct DeviceLoginStartResponse {
        pub device_code: String,
        pub user_code: String,
        pub verification_url: String,
        pub expires_at_unix: u64,
        pub poll_interval_secs: u64,
    }

    pub struct DeviceLoginPollResponse {
        pub status: DeviceLoginStatus,
        pub session_token: Option<String>,
        pub expires_at_unix: u64,
        pub identity: Option<SessionIdentity>,
    }

    pub struct BrowserLoginStartRequest {
        pub callback_url: String,
    }

    pub struct BrowserLoginStartResponse {
        pub request_id: String,
        pub request_secret: String,
        pub authorization_url: String,
        pub expires_at_unix: u64,
    }

    pub struct BrowserLoginExchangeRequest {
        pub request_secret: String,
        pub callback_code: String,
    }

    pub struct CliExchangeGrantExchangeRequest {
        pub exchange_token: String,
    }

    pub struct CliSessionTokenResponse {
        pub session_token: String,
        pub expires_at_unix: u64,
        pub identity: SessionIdentity,
    }

    pub struct CliSessionRotationRequest {
        pub session_token: String,
    }

    pub struct CliSessionStatusResponse {
        pub user: UserResponse,
        pub token_rotation_due: bool,
    }

    pub struct CreateRepoRequest {
        pub name: String,
        pub file_default_zone: Option<ZoneId>,
        pub vcs_backend: Option<VcsBackend>,
    }

    pub struct UpdateRepoMetadataRequest {
        pub description: Option<String>,
        pub website_url: Option<String>,
    }

    pub struct CreateRepoResponse {
        pub repo: RepoSummaryResponse,
        pub init: RepoInitResponse,
    }

    pub struct RepoSummaryResponse {
        pub description: Option<String>,
        pub website_url: Option<String>,
        pub id: String,
        pub owner_handle: String,
        pub name: String,
        pub git_remote_url: String,
        pub lifecycle_state: RepoLifecycleState,
        #[serde(default)]
        pub vcs_backend: VcsBackend,
        pub change_version: u64,
        pub content_version: u64,
        pub access: RepositoryAccessResponse,
        pub zones: Vec<ZoneId>,
        pub views: Vec<ViewDefinition>,
        pub open_request_count: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub max_push_bytes: Option<u64>,
    }

    pub struct OwnerProfileResponse {
        pub handle: String,
        pub repositories: Vec<RepoSummaryResponse>,
    }

    pub struct RepositoryAccessResponse {
        pub actor: RepositoryActor,
        pub view: Option<ViewId>,
        pub can_push: bool,
        pub can_change_file_visibility: bool,
        pub can_manage_members: bool,
        pub can_delete_repo: bool,
    }

    pub struct RepoInitResponse {
        pub repo: RepoSummaryResponse,
        pub git_remote_url: String,
        pub remote_name: String,
        pub push_branch: String,
    }

    pub struct RepoConfigResponse {
        pub config: RepoConfig,
        pub config_hash: String,
        pub lifecycle_state: RepoLifecycleState,
        pub access: RepositoryAccessResponse,
        pub head_oid: Option<String>,
        #[serde(default)]
        pub vcs_backend: VcsBackend,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub max_push_bytes: Option<u64>,
    }

    pub struct RequestListResponse {
        pub requests: Vec<RequestListItemResponse>,
        pub next_cursor: Option<String>,
    }

    pub struct RequestDetailResponse {
        pub stack_navigation: RequestStackNavigationResponse,
        pub request: RequestSummaryResponse,
        pub author: Option<RequestActorSummaryResponse>,
        pub author_record: Option<crate::RequestAuthorRecordResponse>,
        pub claimer: Option<RequestActorSummaryResponse>,
        pub closer: Option<RequestActorSummaryResponse>,
        pub asker: Option<RequestAskerResponse>,
        pub diff_stat: Option<RequestDiffStatResponse>,
        pub links: RequestLinksResponse,
        pub resolution_rollup: RequestResolutionRollupResponse,
    }

    #[derive(Copy, Eq, PartialEq)]
    pub struct RequestDiffStatResponse {
        pub additions: u64,
        pub deletions: u64,
        pub changed_files: u64,
    }

    #[derive(Copy, Eq, PartialEq)]
    #[serde(tag = "kind", rename_all = "lowercase")]
    #[cfg_attr(feature = "ts", ts(rename_all = "lowercase"))]
    pub enum FileLineChangesResponse {
        Text { additions: u64, deletions: u64 },
        Binary,
    }

    pub struct RequestStateResponse {
        pub viewer: Option<RequestActorSummaryResponse>,
        pub detail: RequestDetailResponse,
        pub checks: crate::RequestChecksResponse,
        pub auto_merge: crate::RequestAutoMergeResponse,
    }

    pub struct CreateRequestRatingRequest {
        pub score: u8,
        pub reason: String,
    }

    pub struct RequestRatingResponse {
        pub id: String,
        pub request_id: String,
        pub rater: RequestActorSummaryResponse,
        pub subject: RequestActorSummaryResponse,
        pub score: u8,
        pub reason: String,
        pub created_at_unix: u64,
    }

    pub struct RequestRatingsResponse {
        pub ratings: Vec<RequestRatingResponse>,
        pub eligible_subject: Option<RequestActorSummaryResponse>,
    }

    pub struct RequestMutationResponse {
        pub request: RequestSummaryResponse,
    }

    pub struct RequestSummaryResponse {
        pub id: String,
        pub handle: String,
        pub title: String,
        pub description_markdown: String,
        pub ask: Option<RequestAskResponse>,
        pub change: Option<RequestChangeResponse>,
        pub author_user_id: Option<String>,
        pub author_role: RequestActorRole,
        pub view: ViewId,
        pub state: RequestState,
        pub activity_version: u64,
        pub submitted_at_unix: Option<u64>,
        pub closed_at_unix: Option<u64>,
        pub closed_by_user_id: Option<String>,
        pub close_reason: Option<RequestCloseReason>,
        pub merged_at_unix: Option<u64>,
        pub merged_by_user_id: Option<String>,
        #[cfg_attr(
            feature = "ts",
            schemars(with = "Option<crate::git_oid::GitOidSchema>"),
            ts(as = "Option<crate::git_oid::GitOidSchema>")
        )]
        pub merged_head_oid: Option<GitOid>,
        #[cfg_attr(
            feature = "ts",
            schemars(with = "Option<crate::git_oid::GitOidSchema>"),
            ts(as = "Option<crate::git_oid::GitOidSchema>")
        )]
        pub merged_main_oid: Option<GitOid>,
        pub created_at_unix: u64,
        pub updated_at_unix: u64,
        pub invitees: Vec<RequestInviteeResponse>,
        pub permissions: RequestPermissionsResponse,
        pub mergeability: RequestMergeabilityResponse,
    }

    pub struct RequestInviteeResponse {
        pub user: RequestActorSummaryResponse,
        pub invited_by_user_id: Option<String>,
        pub created_at_unix: u64,
    }

    pub struct AddRequestInviteeRequest {
        pub handle: String,
    }

    pub struct RemoveRequestInviteeRequest {
        pub handle: String,
    }

    pub struct RequestInviteeMutationResponse {
        pub request: RequestSummaryResponse,
        pub invitee: RequestInviteeResponse,
    }

    pub struct LeaveRequestResponse {
        pub invitee: RequestInviteeResponse,
    }

    pub struct RequestListItemResponse {
        pub stack_parent: Option<RequestStackParentResponse>,
        pub id: String,
        pub handle: String,
        pub title: String,
        pub author_user_id: Option<String>,
        pub author_role: RequestActorRole,
        pub view: ViewId,
        pub change: Option<RequestChangeResponse>,
        pub state: RequestState,
        pub submitted_at_unix: Option<u64>,
        pub updated_at_unix: u64,
        pub mergeability: RequestMergeabilityResponse,
        pub diff_stat: Option<RequestDiffStatResponse>,
    }

    pub struct RequestPermissionsResponse {
        pub can_view_activity: bool,
        pub can_open_discussion: bool,
        pub can_reply_to_discussion: bool,
        pub can_wait_after_reply: bool,
        pub can_comment_on_change: bool,
        pub can_edit_identity: bool,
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

    pub struct RequestMergeabilityResponse {
        pub status: RequestMergeabilityStatus,
        #[cfg_attr(
            feature = "ts",
            schemars(with = "Option<crate::git_oid::GitOidSchema>"),
            ts(as = "Option<crate::git_oid::GitOidSchema>")
        )]
        pub current_main_oid: Option<GitOid>,
        #[cfg_attr(
            feature = "ts",
            schemars(with = "Option<crate::git_oid::GitOidSchema>"),
            ts(as = "Option<crate::git_oid::GitOidSchema>")
        )]
        pub request_head_oid: Option<GitOid>,
        pub reason: Option<String>,
        pub conflicts: Option<RequestMainConflictsResponse>,
    }

    pub struct RequestMainConflictsResponse {
        pub paths: Vec<String>,
        pub total: u32,
    }

    pub struct RequestEventResponse {
        pub id: String,
        pub position: u64,
        pub actor: Option<RequestActorSummaryResponse>,
        pub kind: RequestEventKind,
        pub payload: RequestEventPayload,
        pub created_at_unix: u64,
    }

    pub struct RequestActorSummaryResponse {
        pub id: String,
        pub handle: String,
    }

    pub struct RequestDiscussionReplyReferenceResponse {
        pub id: String,
        pub position: u64,
        pub author: Option<RequestDiscussionAuthorResponse>,
        pub body_markdown: String,
    }

    pub struct RequestDiscussionReplyResponse {
        pub id: String,
        pub discussion_id: String,
        pub position: u64,
        pub author: Option<RequestDiscussionAuthorResponse>,
        pub body_markdown: String,
        pub reply_to: Option<RequestDiscussionReplyReferenceResponse>,
        pub created_at_unix: u64,
    }

    pub struct RequestDiscussionSummaryResponse {
        pub id: String,
        pub request_id: String,
        pub client_discussion_id: String,
        pub opened_position: u64,
        pub last_activity_position: u64,
        pub author: Option<RequestDiscussionAuthorResponse>,
        pub body_markdown: String,
        pub anchor: Option<RequestDiscussionAnchor>,
        pub status: RequestDiscussionStatus,
        pub reply_count: u64,
        pub read_through_position: u64,
        pub unread_count: u64,
        pub latest_replies: Vec<RequestDiscussionReplyResponse>,
        pub created_at_unix: u64,
        pub resolved_at_unix: Option<u64>,
        pub resolved_by: Option<RequestDiscussionResolverResponse>,
    }

    pub struct RequestRevisionCommitResponse {
        pub oid: String,
        pub parent_oids: Vec<String>,
        pub author: Option<String>,
        pub authored_at_unix: u64,
        pub message: String,
        pub change_count: usize,
        pub files: Vec<CommitFileResponse>,
        pub files_truncated: bool,
    }

    pub struct CommitFileResponse {
        pub path: String,
        pub old_path: Option<String>,
        pub kind: FileChangeKind,
        pub old_mode: Option<String>,
        pub new_mode: Option<String>,
        pub old_oid: Option<String>,
        pub new_oid: Option<String>,
        pub label: ZoneId,
        pub lines: FileLineChangesResponse,
    }

    #[derive(Copy, Eq, PartialEq)]
    pub enum RequestRevisionInspectionState {
        Complete,
        Incomplete,
        Unavailable,
    }

    pub struct RequestRevisionResponse {
        pub base: RequestBase,
        pub base_version: u64,
        pub id: String,
        pub position: u64,
        pub actor: Option<RequestActorSummaryResponse>,
        pub old_head_oid: Option<String>,
        pub new_head_oid: Option<String>,
        pub commits: Vec<RequestRevisionCommitResponse>,
        pub inspection: RequestRevisionInspectionState,
        pub created_at_unix: u64,
    }

    pub struct RequestRevisionListResponse {
        pub comparison: Option<RequestComparisonResponse>,
        pub review_revision_id: Option<String>,
        pub revisions: Vec<RequestRevisionResponse>,
        pub has_earlier_revisions: bool,
    }

    pub struct RequestDiscussionPageResponse {
        pub discussions: Vec<RequestDiscussionSummaryResponse>,
        pub next_cursor: Option<String>,
        pub snapshot_version: u64,
    }

    pub struct RequestDiscussionRepliesPageResponse {
        pub replies: Vec<RequestDiscussionReplyResponse>,
        pub next_before_position: Option<u64>,
    }

    pub struct RequestDiscussionMutationResponse {
        pub discussion: RequestDiscussionSummaryResponse,
    }

    pub struct RequestDiscussionReplyMutationResponse {
        pub discussion: RequestDiscussionSummaryResponse,
        pub reply: RequestDiscussionReplyResponse,
    }

    pub struct RequestDiscussionChangesResponse {
        pub discussions: Vec<RequestDiscussionSummaryResponse>,
        pub through_position: u64,
        pub has_more: bool,
    }

    pub struct RequestDiscussionReadResponse {
        pub read_through_position: u64,
    }

    pub struct RequestActivityPageResponse {
        pub events: Vec<RequestEventResponse>,
        pub through_position: u64,
    }

    pub struct StartRequestRequest {
        pub base: Option<RequestBase>,
        pub name: String,
        pub title: Option<String>,
        pub view: ViewId,
        #[serde(default)]
        pub resolves: Vec<String>,
        pub alternative_to: Option<String>,
        #[serde(default)]
        pub derived_from: Vec<RequestSourceInput>,
        pub description_markdown: Option<String>,
    }

    pub struct SubmitRequestRequest {}

    pub struct MergeRequestRequest {
        #[serde(default)]
        pub expected_alternative_revision_ids: Vec<String>,
        #[cfg_attr(
            feature = "ts",
            schemars(with = "crate::git_oid::GitOidSchema"),
            ts(as = "crate::git_oid::GitOidSchema")
        )]
        pub expected_head_oid: GitOid,
    }

    pub struct EditRequestIdentityRequest {
        pub title: Option<String>,
        pub description_markdown: Option<String>,
        pub expected_description_markdown: Option<String>,
    }

    pub struct CreateRequestDiscussionRequest {
        pub body_markdown: String,
        pub client_discussion_id: String,
        pub anchor: Option<RequestDiscussionAnchorInput>,
    }

    pub struct CreateRequestDiscussionReplyRequest {
        pub body_markdown: String,
        pub client_reply_id: String,
        pub reply_to_reply_id: Option<String>,
        pub wait_after_reply: bool,
    }

    pub struct MarkRequestDiscussionReadRequest {
        pub through_position: u64,
    }

    pub struct ReviewFileDiffResponse {
        pub path: String,
        pub old_path: Option<String>,
        pub kind: FileChangeKind,
        pub old_mode: Option<String>,
        pub new_mode: Option<String>,
        pub old_content: Option<ReviewFileContentResponse>,
        pub new_content: Option<ReviewFileContentResponse>,
        #[serde(default)]
        pub patch: Option<ReviewFilePatchResponse>,
    }

    pub struct RequestFileDiffPageResponse {
        pub files: Vec<ReviewFileDiffResponse>,
        pub next_after: Option<String>,
    }

    #[derive(Copy, Default, Eq, PartialEq)]
    #[serde(rename_all = "lowercase")]
    #[cfg_attr(feature = "ts", ts(rename_all = "lowercase"))]
    pub enum ReviewFileDiffFormat {
        #[default]
        Full,
        Hunks,
    }

    pub struct ReviewFilePatchResponse {
        pub unified: String,
        pub old_text: ReviewTextMetricsResponse,
        pub new_text: ReviewTextMetricsResponse,
    }

    #[derive(Copy, Default, Eq, PartialEq)]
    pub struct ReviewTextMetricsResponse {
        pub bytes: u64,
        pub lines: u64,
        pub max_line_bytes: u64,
    }

    #[serde(tag = "kind", rename_all = "lowercase")]
    #[cfg_attr(feature = "ts", ts(rename_all = "lowercase"))]
    pub enum ReviewFileContentResponse {
        Text { text: String },
        Binary { oid: String, size_bytes: u64 },
    }
}
