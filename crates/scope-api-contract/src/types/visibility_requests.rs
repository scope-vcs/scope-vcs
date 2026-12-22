use crate::{RepoConfigFiles, ZoneId};

contract_types! {
    #[serde(deny_unknown_fields)]
    pub struct CreateVisibilityRequest {
        pub config_hash: String,
        pub files: RepoConfigFiles,
        pub reason: String,
    }

    #[serde(deny_unknown_fields)]
    pub struct DecideVisibilityRequest {
        pub approve: bool,
    }

    pub struct VisibilityPathChange {
        pub path: String,
        pub before_zone: ZoneId,
        pub after_zone: ZoneId,
        pub gained: Vec<String>,
        pub lost: Vec<String>,
        pub history_only: bool,
    }

    #[serde(deny_unknown_fields)]
    pub struct VisibilityReviewPolicy {
        pub require_independent_review: bool,
    }

    pub struct VisibilityPreview {
        pub preview_id: String,
        pub require_independent_review: bool,
        pub can_publish: bool,
        pub before: RepoConfigFiles,
        pub after: RepoConfigFiles,
        pub changes: Vec<VisibilityPathChange>,
    }

    pub struct VisibilityRequestResponse {
        pub needs_another_reviewer: bool,
        pub id: String,
        pub reason: String,
        pub author: String,
        pub created_at_unix: u64,
        pub status: String,
        pub decided_by: Option<String>,
        pub decided_at_unix: Option<u64>,
        pub before: RepoConfigFiles,
        pub after: RepoConfigFiles,
        pub changes: Vec<VisibilityPathChange>,
        pub stale: bool,
    }

    pub struct VisibilityRequestSummary {
        pub id: String,
        pub reason: String,
        pub author: String,
        pub created_at_unix: u64,
        pub status: String,
        pub decided_by: Option<String>,
        pub decided_at_unix: Option<u64>,
        pub stale: bool,
    }

    pub struct VisibilityRequestListResponse {
        pub requests: Vec<VisibilityRequestSummary>,
        pub detail: Option<VisibilityRequestResponse>,
        pub next_before: Option<String>,
    }
}
