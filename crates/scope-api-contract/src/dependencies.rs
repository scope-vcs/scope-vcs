use crate::{ViewId, wire::wire_enum};
use scope_domain::dependency_analysis::{
    DependencyCheckStatus as DomainDependencyCheckStatus,
    DependencyCrossingSeverity as DomainDependencyCrossingSeverity,
};
use serde::{Deserialize, Serialize};

wire_enum!(RepositoryDependencyCheckStatus => DomainDependencyCheckStatus {
    Pending,
    Ready,
    Updating,
    Failed,
    Unsupported,
});

wire_enum!(RepositoryDependencyCrossingSeverity => DomainDependencyCrossingSeverity {
    Anyone,
    Assigned,
});

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryDependencyGapResponse {
    pub path: String,
    pub reason: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryDependencyFindingResponse {
    pub source_path: String,
    pub target_path: String,
    pub source_label: ViewId,
    pub target_label: ViewId,
    pub exposed_views: Vec<ViewId>,
    pub severity: RepositoryDependencyCrossingSeverity,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryDependencyReportResponse {
    pub commit_oid: String,
    pub analyzer_version: String,
    pub analyzed_file_count: usize,
    pub unsupported_files: Vec<String>,
    pub gaps: Vec<RepositoryDependencyGapResponse>,
    pub findings: Vec<RepositoryDependencyFindingResponse>,
    pub affected_source_count: usize,
    pub anyone_crossing_count: usize,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryDependencyCheckResponse {
    pub status: RepositoryDependencyCheckStatus,
    pub report: Option<RepositoryDependencyReportResponse>,
    pub error: Option<String>,
}
