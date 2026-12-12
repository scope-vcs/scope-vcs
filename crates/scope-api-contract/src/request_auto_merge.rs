use crate::{GitOid, RequestActorSummaryResponse};
use scope_domain::requests::{
    RequestAutoMergeIntentStatus as DomainRequestAutoMergeIntentStatus,
    RequestAutoMergeStopReason as DomainRequestAutoMergeStopReason,
};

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

contract_types! {
    pub struct AuthorizeRequestAutoMergeRequest {
        pub expected_revision_id: String,
        #[cfg_attr(
            feature = "ts",
            schemars(with = "crate::git_oid::GitOidSchema"),
            ts(as = "crate::git_oid::GitOidSchema")
        )]
        pub expected_head_oid: GitOid,
    }

    pub struct CancelRequestAutoMergeRequest {
        pub expected_intent_id: String,
    }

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
}
