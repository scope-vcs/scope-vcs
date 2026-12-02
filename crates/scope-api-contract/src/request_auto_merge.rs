use crate::{GitOid, RequestActorSummaryResponse, wire_enum};
use scope_domain::requests::{
    RequestAutoMergeIntentStatus as DomainRequestAutoMergeIntentStatus,
    RequestAutoMergeStopReason as DomainRequestAutoMergeStopReason,
};
use serde::{Deserialize, Serialize};

wire_enum!(RequestAutoMergeIntentStatus => DomainRequestAutoMergeIntentStatus {
    Active,
    Cancelled,
    Stopped,
    Fulfilled,
});

wire_enum!(RequestAutoMergeStopReason => DomainRequestAutoMergeStopReason {
    RequestChanged,
    RequestClosed,
    AccessRevoked,
    ChecksFailed,
    ChecksConfigurationError,
    MergeConflict,
    RequestBranchMissing,
    ParentRewritten,
    ParentClosed,
    AncestorBlocked,
    NeedsMainUpdate,
});

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct AuthorizeRequestAutoMergeRequest {
    pub expected_revision_id: String,
    #[cfg_attr(
        feature = "ts",
        schemars(with = "crate::git_oid::GitOidSchema"),
        ts(as = "crate::git_oid::GitOidSchema")
    )]
    pub expected_head_oid: GitOid,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct CancelRequestAutoMergeRequest {
    pub expected_intent_id: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RequestAutoMergeIntentResponse {
    pub id: String,
    pub revision_id: String,
    #[cfg_attr(
        feature = "ts",
        schemars(with = "crate::git_oid::GitOidSchema"),
        ts(as = "crate::git_oid::GitOidSchema")
    )]
    pub head_oid: GitOid,
    pub actor: RequestActorSummaryResponse,
    pub status: RequestAutoMergeIntentStatus,
    pub reason: Option<RequestAutoMergeStopReason>,
    pub created_at_unix: u64,
    pub updated_at_unix: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RequestAutoMergeResponse {
    pub request_id: String,
    pub revision_id: Option<String>,
    #[cfg_attr(
        feature = "ts",
        schemars(with = "Option<crate::git_oid::GitOidSchema>"),
        ts(as = "Option<crate::git_oid::GitOidSchema>")
    )]
    pub head_oid: Option<GitOid>,
    pub intent: Option<RequestAutoMergeIntentResponse>,
    pub waiting_reason: Option<String>,
    pub can_enable: bool,
    pub can_cancel: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_merge_status_and_reason_have_stable_wire_names() {
        assert_eq!(
            serde_json::to_value(RequestAutoMergeIntentStatus::Active).unwrap(),
            "Active"
        );
        for (reason, wire_name) in [
            (
                DomainRequestAutoMergeStopReason::ChecksFailed,
                "ChecksFailed",
            ),
            (
                DomainRequestAutoMergeStopReason::ParentRewritten,
                "ParentRewritten",
            ),
            (
                DomainRequestAutoMergeStopReason::ParentClosed,
                "ParentClosed",
            ),
            (
                DomainRequestAutoMergeStopReason::AncestorBlocked,
                "AncestorBlocked",
            ),
        ] {
            let wire = RequestAutoMergeStopReason::from(reason);
            assert_eq!(serde_json::to_value(wire).unwrap(), wire_name);
            let decoded: RequestAutoMergeStopReason =
                serde_json::from_value(serde_json::json!(wire_name)).unwrap();
            assert_eq!(DomainRequestAutoMergeStopReason::from(decoded), reason);
        }
    }
}
