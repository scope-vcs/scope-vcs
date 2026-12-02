use crate::{
    GitHubAccountResponse, GitOid, RequestActorSummaryResponse, RequestBase, RequestCloseReason,
    RequestStackStatus, RequestSummaryResponse, ViewId,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(tag = "kind", rename_all = "snake_case"))]
pub enum RequestAskOriginResponse {
    Native,
    #[serde(rename = "github_issue")]
    #[cfg_attr(feature = "ts", ts(rename = "github_issue"))]
    GitHubIssue {
        github_issue_number: u64,
        source_url: String,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(tag = "kind", rename_all = "snake_case"))]
pub enum RequestAskerResponse {
    User {
        user: RequestActorSummaryResponse,
    },
    #[serde(rename = "github")]
    #[cfg_attr(feature = "ts", ts(rename = "github"))]
    GitHub {
        account: GitHubAccountResponse,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RequestAskResponse {
    pub handle: String,
    pub number: u64,
    pub origin: RequestAskOriginResponse,
    pub text_markdown: String,
    pub asked_at_unix: u64,
    pub suggested_branch_name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RequestChangeResponse {
    pub branch_name: String,
    pub base: RequestBase,
    pub base_version: u64,
    pub stack_status: RequestStackStatus,
    pub stack_depth: u32,
    #[cfg_attr(
        feature = "ts",
        schemars(with = "crate::git_oid::GitOidSchema"),
        ts(as = "crate::git_oid::GitOidSchema")
    )]
    pub main_ancestor_oid: GitOid,
    #[cfg_attr(
        feature = "ts",
        schemars(with = "crate::git_oid::GitOidSchema"),
        ts(as = "crate::git_oid::GitOidSchema")
    )]
    pub head_oid: GitOid,
    pub pushed_at_unix: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RequestResolutionRollupResponse {
    pub total: u64,
    pub merged: u64,
    pub open: u64,
}

#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct CreateRequestAskRequest {
    pub title: String,
    pub text_markdown: String,
    pub view: Option<ViewId>,
}

#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct AttachRequestChangeRequest {
    pub name: String,
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub struct CloseRequestQuery {
    pub reason: Option<RequestCloseReason>,
    pub named_request: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RequestCloseResponse {
    pub deleted: bool,
    pub request: Option<RequestSummaryResponse>,
}
