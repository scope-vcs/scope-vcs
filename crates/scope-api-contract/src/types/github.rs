use crate::{GitHubCheckConclusion, GitHubCheckStatus, RequestActorSummaryResponse, ZoneId};
use scope_domain::github::{
    connection::GitHubDisconnectReason, connection_test::GitHubConnectionTestStep,
    import::GitHubImportState,
};
use scope_domain::requests::GitHubPushState;

wire_enum!(
    #[serde(rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(rename_all = "snake_case"))]
    GitHubImportStateResponse => GitHubImportState {
    Queued, Running, Succeeded, Failed,
}
);

wire_enum!(
    #[serde(rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(rename_all = "snake_case"))]
    GitHubConnectionTestStepResponse => GitHubConnectionTestStep {
    Installation, Repository, Permissions,
}
);

wire_enum!(
    #[serde(rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(rename_all = "snake_case"))]
    GitHubMainPushStateResponse => GitHubPushState {
    Queued, Running, Succeeded, Failed,
}
);

wire_enum!(
    #[serde(rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(rename_all = "snake_case"))]
    GitHubDisconnectReasonResponse => GitHubDisconnectReason {
    AppUninstalled, InstallationSuspended, RepositoryRemoved,
}
);

contract_types! {
    #[derive(Copy, Eq, PartialEq)]
    #[serde(rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(rename_all = "snake_case"))]
    pub enum GitHubCheckRunsVerdictResponse { Yes, Maybe, No }
}

contract_types! {
    pub struct GitHubConnectionResponse {
        pub configured: bool,
        pub connection: Option<GitHubConnectionDetailsResponse>,
        pub required_checks: Vec<String>,
        pub review_bots: Vec<GitHubReviewBotResponse>,
        pub unlisted_review_bots: Vec<GitHubUnlistedReviewBotResponse>,
        pub can_confirm_public: bool,
        pub can_publish_main: bool,
        pub run_import_count: u32,
        pub run_import: Option<GitHubRunImportResponse>,
        pub issue_import_default_view: Option<String>,
        pub issue_import: Option<GitHubIssueImportResponse>,
    }

    pub struct GitHubIssueImportResponse {
        pub state: GitHubImportStateResponse,
        pub view: String,
        pub imported_count: u32,
        pub already_imported_count: u32,
        pub skipped_count: u32,
        pub error: Option<String>,
        pub queued_at_unix: u64,
        pub finished_at_unix: Option<u64>,
    }

    pub struct StartGitHubIssueImportRequest {
        pub view: String,
    }

    pub struct GitHubRunImportResponse {
        pub state: GitHubImportStateResponse,
        pub run_count: u32,
        pub imported_count: u32,
        pub error: Option<String>,
        pub queued_at_unix: u64,
        pub finished_at_unix: Option<u64>,
    }

    pub struct GitHubConnectionTestResponse {
        pub results: Vec<GitHubConnectionTestResultResponse>,
    }

    pub struct GitHubConnectionTestResultResponse {
        pub step: GitHubConnectionTestStepResponse,
        pub passed: bool,
        pub message: String,
    }

    pub struct GitHubCheckRunsResponse {
        pub verdict: GitHubCheckRunsVerdictResponse,
        pub reason: Option<String>,
    }

    pub struct GitHubChecksResponse {
        pub workflows: Vec<GitHubWorkflowSummaryResponse>,
        pub checks: Vec<GitHubCatalogCheckResponse>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub incomplete: Option<bool>,
    }

    pub struct GitHubWorkflowSummaryResponse {
        pub path: String,
        pub name: String,
        pub runs: GitHubCheckRunsResponse,
        pub triggers: Vec<String>,
        pub runtime_named_jobs: Vec<String>,
    }

    pub struct GitHubCatalogCheckResponse {
        pub name: String,
        pub workflow_path: Option<String>,
        pub runs: Option<GitHubCheckRunsResponse>,
        pub required_on_github: bool,
        pub reported_on_main: bool,
    }

    pub struct GitHubWorkflowRunsResponse {
        pub configured: bool,
        pub github: Option<GitHubWorkflowRunListResponse>,
    }

    pub struct GitHubWorkflowRunListResponse {
        pub actions_url: String,
        pub workflow_runs: Vec<GitHubWorkflowRunResponse>,
        pub next_cursor: Option<String>,
    }

    pub struct GitHubWorkflowNamesResponse {
        pub workflows: Vec<String>,
    }

    pub struct GitHubWorkflowRunResponse {
        pub id: u64,
        pub workflow_name: String,
        pub branch: Option<String>,
        pub head_oid: String,
        pub event: String,
        pub status: GitHubCheckStatus,
        pub conclusion: Option<GitHubCheckConclusion>,
        pub html_url: String,
        pub run_started_at_unix: Option<u64>,
        pub updated_at_unix: u64,
        pub request_id: Option<String>,
    }

    pub struct GitHubWorkflowRunDetailResponse {
        pub run: GitHubWorkflowRunResponse,
        pub jobs: Vec<GitHubWorkflowJobResponse>,
        pub jobs_not_read_yet: bool,
        pub opening_job_id: Option<u64>,
        pub opening_job_log: Option<GitHubWorkflowJobLogResponse>,
    }

    pub struct GitHubWorkflowJobResponse {
        pub id: u64,
        pub name: String,
        pub status: GitHubCheckStatus,
        pub conclusion: Option<GitHubCheckConclusion>,
        pub started_at_unix: Option<u64>,
        pub completed_at_unix: Option<u64>,
        pub html_url: String,
        pub steps: Vec<GitHubWorkflowStepResponse>,
    }

    pub struct GitHubWorkflowStepResponse {
        pub number: u32,
        pub name: String,
        pub status: GitHubCheckStatus,
        pub conclusion: Option<GitHubCheckConclusion>,
        pub started_at_unix: Option<u64>,
        pub completed_at_unix: Option<u64>,
    }

    pub struct SetGitHubRunImportCountRequest {
        pub count: u32,
    }

    pub struct GitHubReviewBotResponse {
        pub login: String,
        pub required: bool,
    }

    pub struct GitHubUnlistedReviewBotResponse {
        pub login: String,
        pub avatar_url: Option<String>,
        pub review_count: u64,
        pub pull_request_count: u64,
        pub last_skipped_at_unix: u64,
    }

    pub struct SetGitHubReviewBotsRequest {
        pub bots: Vec<GitHubReviewBotRequest>,
    }

    pub struct GitHubReviewBotRequest {
        pub login: String,
        pub required: bool,
    }

    pub struct SetGitHubReviewBotPullRequestsRequest {
        pub enabled: bool,
    }

    pub struct SetGitHubReviewRequestCommentRequest {
        pub comment: String,
    }

    pub struct SetGitHubRequiredChecksRequest {
        pub names: Vec<String>,
    }

    pub struct GitHubConnectionDetailsResponse {
        pub github_full_name: String,
        pub github_url: String,
        pub connected_by: Option<RequestActorSummaryResponse>,
        pub connected_at_unix: u64,
        pub disconnected: Option<GitHubDisconnectionResponse>,
        pub public_on_github: bool,
        pub public_confirmed: bool,
        pub open_review_bot_pull_requests: bool,
        pub review_request_comment: Option<String>,
        pub main_publication: GitHubMainPublicationResponse,
        pub main_sync: Option<GitHubMainSyncResponse>,
    }

    pub struct GitHubMainPublicationResponse {
        pub enabled: bool,
        pub latest: Option<GitHubMainPushResponse>,
    }

    pub struct GitHubMainPushResponse {
        pub state: GitHubMainPushStateResponse,
        pub commit_oid: String,
        pub error: Option<String>,
        pub updated_at_unix: u64,
    }

    pub struct SetGitHubMainPublicationRequest {
        pub enabled: bool,
    }

    pub struct GitHubMainSyncResponse {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub agent_tools_blocked: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub import_paths: Option<Vec<String>>,
        pub state: GitHubImportStateResponse,
        pub error: Option<String>,
        pub conflict_request_id: Option<String>,
        pub finished_at_unix: Option<u64>,
    }

    pub struct SetGitHubMainSyncRequest {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub preserve_agent_tools: Option<bool>,
        pub enabled: bool,
    }

    pub struct GitHubDisconnectionResponse {
        pub reason: GitHubDisconnectReasonResponse,
        pub at_unix: u64,
    }

    pub struct GitHubAuthorizeResponse {
        pub authorize_url: String,
    }

    pub struct GitHubSetupRequest {
        pub state: String,
        pub code: String,
    }

    pub struct GitHubSetupResponse {
        pub owner_handle: String,
        pub repo_name: Option<String>,
        pub repositories: Vec<GitHubRepositoryResponse>,
        pub install_url: String,
        pub grant: String,
        pub run_import_count: u32,
    }

    pub struct GitHubRepositoryResponse {
        pub id: u64,
        pub full_name: String,
        pub private: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub default_branch: Option<String>,
    }

    pub struct ConnectGitHubRepositoryRequest {
        pub grant: String,
        pub github_repository_id: u64,
        #[serde(default)]
        pub acknowledge_public: bool,
        pub run_import_count: u32,
    }

    pub struct ImportGitHubRepositoryRequest {
        pub grant: String,
        pub github_repository_id: u64,
        pub name: String,
        pub file_default_zone: Option<ZoneId>,
        #[serde(default)]
        pub acknowledge_public: bool,
        pub keep_in_sync: bool,
        #[serde(default)]
        pub team_view: bool,
        #[serde(default)]
        pub preserve_agent_tools: bool,
    }

    #[derive(Default)]
    pub struct GitHubAuthorizeRequest {
        #[serde(default)]
        pub web_origin: Option<String>,
    }
}

contract_types! {
    #[serde(tag = "state", rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(tag = "state", rename_all = "snake_case"))]
    pub enum GitHubWorkflowJobLogResponse {
        Kept {
            text: String,
            truncated: bool,
            fetched: bool,
        },
        Expired,
        NotRun,
        Pending,
    }
}
