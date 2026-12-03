use crate::{
    RepositoryDependencyCheckStatus, RepositoryDependencyEdgeKind,
    RepositoryDependencyEdgePrecision, RepositoryDependencyFindingResponse,
    RepositoryDependencyNodeKind, RepositoryViewClosureMatrixDetailResponse, ViewId, ZoneId,
    wire::wire_enum,
};
use scope_domain::dependency_graph::{
    DependencyGraphDiff, DependencyGraphEdgeInput, DependencyRoot,
    DependencyRootKind as DomainDependencyRootKind, DivergentResolution, FileReachabilityEntry,
    FileReachabilityStatus as DomainFileReachabilityStatus,
    ReachabilityProfile as DomainReachabilityProfile, RepositoryReachability,
    ViewProjectionSummary, VisibilityMove, VisibilityWhatIfResult,
};
use serde::{Deserialize, Serialize};

wire_enum!(RepositoryDependencyRootKind => DomainDependencyRootKind {
    PackageEntry,
    FrameworkRoute,
    Test,
    Script,
    Workflow,
    Configured,
});

wire_enum!(RepositoryReachabilityProfile => DomainReachabilityProfile {
    Production,
    All,
});

wire_enum!(RepositoryFileReachabilityStatus => DomainFileReachabilityStatus {
    Reachable,
    NoKnownReferences,
    UnknownDueToGaps,
});

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryDependencyRootResponse {
    pub path: String,
    pub kind: RepositoryDependencyRootKind,
    pub source: String,
}

impl From<DependencyRoot> for RepositoryDependencyRootResponse {
    fn from(root: DependencyRoot) -> Self {
        Self {
            path: root.path,
            kind: root.kind.into(),
            source: root.source,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryFileReachabilityEntryResponse {
    pub path: String,
    pub status: RepositoryFileReachabilityStatus,
    pub witness_path: Vec<String>,
    pub witness_omitted_count: usize,
    pub root: Option<RepositoryDependencyRootResponse>,
    pub reasons: Vec<String>,
    pub excluded_generated_or_vendored: bool,
}

impl From<FileReachabilityEntry> for RepositoryFileReachabilityEntryResponse {
    fn from(entry: FileReachabilityEntry) -> Self {
        Self {
            path: entry.path,
            status: entry.status.into(),
            witness_path: entry.witness_path,
            witness_omitted_count: entry.witness_omitted_count,
            root: entry.root.map(Into::into),
            reasons: entry.reasons,
            excluded_generated_or_vendored: entry.excluded_generated_or_vendored,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryDependencyReachabilityDetailResponse {
    pub commit_oid: String,
    pub profile: RepositoryReachabilityProfile,
    pub roots: Vec<RepositoryDependencyRootResponse>,
    pub entries: Vec<RepositoryFileReachabilityEntryResponse>,
    pub reachable_count: usize,
    pub no_known_references_count: usize,
    pub unknown_count: usize,
}

impl From<RepositoryReachability> for RepositoryDependencyReachabilityDetailResponse {
    fn from(reachability: RepositoryReachability) -> Self {
        Self {
            commit_oid: reachability.commit_oid,
            profile: reachability.profile.into(),
            roots: reachability.roots.into_iter().map(Into::into).collect(),
            entries: reachability.entries.into_iter().map(Into::into).collect(),
            reachable_count: reachability.reachable_count,
            no_known_references_count: reachability.no_known_references_count,
            unknown_count: reachability.unknown_count,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryDependencyReachabilityResponse {
    pub status: RepositoryDependencyCheckStatus,
    pub reachability: Option<RepositoryDependencyReachabilityDetailResponse>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryVisibilityMoveRequest {
    pub path: String,
    pub target_zone: ZoneId,
}

impl From<RepositoryVisibilityMoveRequest> for VisibilityMove {
    fn from(request: RepositoryVisibilityMoveRequest) -> Self {
        Self {
            path: request.path,
            target_zone: request.target_zone.into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryVisibilityWhatIfRequest {
    pub moves: Vec<RepositoryVisibilityMoveRequest>,
}

impl RepositoryVisibilityWhatIfRequest {
    pub fn into_moves(self) -> Vec<VisibilityMove> {
        self.moves.into_iter().map(Into::into).collect()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryVisibilityWhatIfDetailResponse {
    pub commit_oid: String,
    pub before_crossing_count: usize,
    pub after_crossing_count: usize,
    pub before_anyone_count: usize,
    pub after_anyone_count: usize,
    pub introduced_crossing_count: usize,
    pub resolved_crossing_count: usize,
    pub introduced_crossings: Vec<RepositoryDependencyFindingResponse>,
    pub resolved_crossings: Vec<RepositoryDependencyFindingResponse>,
    pub after_matrix: RepositoryViewClosureMatrixDetailResponse,
}

impl From<VisibilityWhatIfResult> for RepositoryVisibilityWhatIfDetailResponse {
    fn from(result: VisibilityWhatIfResult) -> Self {
        Self {
            commit_oid: result.commit_oid,
            before_crossing_count: result.before_crossing_count,
            after_crossing_count: result.after_crossing_count,
            before_anyone_count: result.before_anyone_count,
            after_anyone_count: result.after_anyone_count,
            introduced_crossing_count: result.introduced_crossing_count,
            resolved_crossing_count: result.resolved_crossing_count,
            introduced_crossings: result
                .introduced_crossings
                .into_iter()
                .map(Into::into)
                .collect(),
            resolved_crossings: result
                .resolved_crossings
                .into_iter()
                .map(Into::into)
                .collect(),
            after_matrix: result.after_matrix.into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryVisibilityWhatIfResponse {
    pub status: RepositoryDependencyCheckStatus,
    pub what_if: Option<RepositoryVisibilityWhatIfDetailResponse>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryDependencyDiffEdgeResponse {
    pub source_kind: RepositoryDependencyNodeKind,
    pub source_key: String,
    pub target_kind: RepositoryDependencyNodeKind,
    pub target_key: String,
    pub kind: RepositoryDependencyEdgeKind,
    pub precision: RepositoryDependencyEdgePrecision,
}

impl From<DependencyGraphEdgeInput> for RepositoryDependencyDiffEdgeResponse {
    fn from(edge: DependencyGraphEdgeInput) -> Self {
        Self {
            source_kind: edge.source_kind.into(),
            source_key: edge.source_key,
            target_kind: edge.target_kind.into(),
            target_key: edge.target_key,
            kind: edge.kind.into(),
            precision: edge.precision.into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryRequestDependencyDiffDetailResponse {
    pub base_commit_oid: String,
    pub head_commit_oid: String,
    pub added_edges: Vec<RepositoryDependencyDiffEdgeResponse>,
    pub removed_edges: Vec<RepositoryDependencyDiffEdgeResponse>,
    pub added_edge_count: usize,
    pub removed_edge_count: usize,
    pub new_crossing_count: usize,
    pub resolved_crossing_count: usize,
    pub new_crossings: Vec<RepositoryDependencyFindingResponse>,
    pub resolved_crossings: Vec<RepositoryDependencyFindingResponse>,
    pub newly_unreferenced_files: Vec<String>,
}

impl From<DependencyGraphDiff> for RepositoryRequestDependencyDiffDetailResponse {
    fn from(diff: DependencyGraphDiff) -> Self {
        Self {
            base_commit_oid: diff.base_commit_oid,
            head_commit_oid: diff.head_commit_oid,
            added_edges: diff.added_edges.into_iter().map(Into::into).collect(),
            removed_edges: diff.removed_edges.into_iter().map(Into::into).collect(),
            added_edge_count: diff.added_edge_count,
            removed_edge_count: diff.removed_edge_count,
            new_crossing_count: diff.new_crossing_count,
            resolved_crossing_count: diff.resolved_crossing_count,
            new_crossings: diff.new_crossings.into_iter().map(Into::into).collect(),
            resolved_crossings: diff
                .resolved_crossings
                .into_iter()
                .map(Into::into)
                .collect(),
            newly_unreferenced_files: diff.newly_unreferenced_files,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryRequestDependencyDiffResponse {
    pub status: RepositoryDependencyCheckStatus,
    pub diff: Option<RepositoryRequestDependencyDiffDetailResponse>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryDivergentResolutionResponse {
    pub view_id: ViewId,
    pub source_path: String,
    pub full_target: Option<String>,
    pub projected_target: Option<String>,
    pub edge_kind: RepositoryDependencyEdgeKind,
}

impl From<DivergentResolution> for RepositoryDivergentResolutionResponse {
    fn from(resolution: DivergentResolution) -> Self {
        Self {
            view_id: resolution.view_id.into(),
            source_path: resolution.source_path,
            full_target: resolution.full_target,
            projected_target: resolution.projected_target,
            edge_kind: resolution.edge_kind.into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryViewProjectionSummaryResponse {
    pub view_id: ViewId,
    pub view_name: String,
    pub status: RepositoryDependencyCheckStatus,
    pub view_manifest_hash: Option<String>,
    pub node_count: usize,
    pub edge_count: usize,
    pub gap_count: usize,
    pub comparison_available: bool,
    pub divergent_resolutions: Vec<RepositoryDivergentResolutionResponse>,
    pub error: Option<String>,
}

impl From<ViewProjectionSummary> for RepositoryViewProjectionSummaryResponse {
    fn from(summary: ViewProjectionSummary) -> Self {
        Self {
            view_id: summary.view_id.into(),
            view_name: summary.view_name,
            status: summary.status.into(),
            view_manifest_hash: summary.view_manifest_hash,
            node_count: summary.node_count,
            edge_count: summary.edge_count,
            gap_count: summary.gap_count,
            comparison_available: summary.comparison_available,
            divergent_resolutions: summary
                .divergent_resolutions
                .into_iter()
                .map(Into::into)
                .collect(),
            error: summary.error,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryDependencyProjectionsResponse {
    pub status: RepositoryDependencyCheckStatus,
    pub commit_oid: Option<String>,
    pub projections: Vec<RepositoryViewProjectionSummaryResponse>,
    pub error: Option<String>,
}
