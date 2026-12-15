use crate::{
    GitOid, RequestCheckEvaluationState, RequestChecksOutcome, RequestMergeabilityResponse,
    RequestReviewBotState,
};
use scope_domain::requests::{
    GitHubCheckConclusion as DomainGitHubCheckConclusion,
    GitHubCheckStatus as DomainGitHubCheckStatus,
};

wire_enum!(
    #[serde(rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(rename_all = "snake_case"))]
    GitHubCheckStatus => DomainGitHubCheckStatus {
        Queued,
        InProgress,
        Completed,
        Waiting,
        Requested,
        Pending,
    }
);

wire_enum!(
    #[serde(rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(rename_all = "snake_case"))]
    GitHubCheckConclusion => DomainGitHubCheckConclusion {
        Success,
        Neutral,
        Skipped,
        Failure,
        Cancelled,
        TimedOut,
        ActionRequired,
        Stale,
        StartupFailure,
    }
);

contract_types! {
    pub struct RequestCheckResponse {
        pub name: String,
        pub status: Option<GitHubCheckStatus>,
        pub conclusion: Option<GitHubCheckConclusion>,
        pub details_url: Option<String>,
        pub run: Option<RequestCheckRunResponse>,
    }

    pub struct RequestCheckRunResponse {
        pub run_id: String,
        pub workflow_name: String,
        pub job_id: String,
    }

    #[derive(Copy, Eq, PartialEq)]
    #[serde(rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(rename_all = "snake_case"))]
    pub enum RequestGitHubPushState {
        AwaitingApproval,
        Sending,
        Sent,
        Failed,
    }

    pub struct RequestGitHubPushResponse {
        pub state: RequestGitHubPushState,
        pub branch: String,
        pub error: Option<String>,
    }

    #[derive(Copy, Eq, PartialEq)]
    #[serde(rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(rename_all = "snake_case"))]
    pub enum RequestGitHubPullRequestState {
        Opening,
        Open,
        Closed,
        #[serde(rename = "closed_on_github")]
        #[cfg_attr(feature = "ts", ts(rename = "closed_on_github"))]
        ClosedOnGitHub,
        Merged,
        Failed,
    }

    pub struct RequestGitHubPullRequestResponse {
        pub state: RequestGitHubPullRequestState,
        pub number: Option<u64>,
        pub url: Option<String>,
        pub error: Option<String>,
    }

    pub struct RequestReviewBotResponse {
        pub login: String,
        pub required: bool,
        pub state: RequestReviewBotState,
    }

    pub struct ApproveRequestChecksRequest {
        #[cfg_attr(
            feature = "ts",
            schemars(with = "crate::git_oid::GitOidSchema"),
            ts(as = "crate::git_oid::GitOidSchema")
        )]
        pub expected_head_oid: GitOid,
    }

    pub struct RequestChecksResponse {
        pub request_id: String,
        #[cfg_attr(
            feature = "ts",
            schemars(with = "Option<crate::git_oid::GitOidSchema>"),
            ts(as = "Option<crate::git_oid::GitOidSchema>")
        )]
        pub head_oid: Option<GitOid>,
        pub state: Option<RequestCheckEvaluationState>,
        pub outcome: RequestChecksOutcome,
        pub message: Option<String>,
        pub checks: Vec<RequestCheckResponse>,
        pub can_approve: bool,
        pub github_push: Option<RequestGitHubPushResponse>,
        pub github_pull_request: Option<RequestGitHubPullRequestResponse>,
        pub review_bots: Vec<RequestReviewBotResponse>,
        pub review_bots_enforced: bool,
        pub changes_github_workflows: bool,
        pub changes_build_scripts: bool,
        pub private_request_on_public_github: bool,
        pub mergeability: RequestMergeabilityResponse,
    }
}
