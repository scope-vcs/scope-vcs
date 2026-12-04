use crate::{ViewId, wire::wire_enum};
use scope_domain::{
    dependency_analysis::{
        DependencyCheckStatus as DomainDependencyCheckStatus,
        DependencyCrossingSeverity as DomainDependencyCrossingSeverity,
        DependencyEdgeKind as DomainDependencyEdgeKind, DependencyFinding, DependencyGap,
    },
    dependency_graph::{
        BlastRadius, DependencyEdgePrecision as DomainDependencyEdgePrecision, DependencyNeighbor,
        DependencyNodeCoverage as DomainDependencyNodeCoverage,
        DependencyNodeKind as DomainDependencyNodeKind, FileDependencyMap, ViewClosureMatrix,
    },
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
    pub crossing_count: usize,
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

wire_enum!(RepositoryDependencyNodeKind => DomainDependencyNodeKind {
    File,
    Package,
    External,
});

wire_enum!(RepositoryDependencyEdgePrecision => DomainDependencyEdgePrecision {
    Confirmed,
    Heuristic,
});

wire_enum!(RepositoryDependencyNodeCoverage => DomainDependencyNodeCoverage {
    Analyzed,
    Unsupported,
    Package,
    External,
});

wire_enum!(RepositoryDependencyEdgeKind => DomainDependencyEdgeKind {
    Import,
    TypeImport,
    ReExport,
    TypeReExport,
    DynamicImport,
    Require,
    SideEffectImport,
    PackageRoot,
    Dependency,
    DevDependency,
    BuildDependency,
    Module,
    Include,
    CrateReference,
    ExternCrate,
    TestModule,
    TestInclude,
    TestCrateReference,
    TestExternCrate,
    PackageMember,
    ConfigReference,
});

impl From<DependencyGap> for RepositoryDependencyGapResponse {
    fn from(gap: DependencyGap) -> Self {
        Self {
            path: gap.path,
            reason: gap.reason,
        }
    }
}

impl From<DependencyFinding> for RepositoryDependencyFindingResponse {
    fn from(finding: DependencyFinding) -> Self {
        Self {
            source_path: finding.source_path,
            target_path: finding.target_path,
            source_label: finding.source_label.into(),
            target_label: finding.target_label.into(),
            exposed_views: finding.exposed_views.into_iter().map(Into::into).collect(),
            severity: finding.severity.into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryDependencyNeighborResponse {
    pub key: String,
    pub node_kind: RepositoryDependencyNodeKind,
    pub edge_kind: RepositoryDependencyEdgeKind,
    pub precision: RepositoryDependencyEdgePrecision,
    pub coverage: RepositoryDependencyNodeCoverage,
    pub language: Option<String>,
}

impl From<DependencyNeighbor> for RepositoryDependencyNeighborResponse {
    fn from(neighbor: DependencyNeighbor) -> Self {
        Self {
            key: neighbor.key,
            node_kind: neighbor.node_kind.into(),
            edge_kind: neighbor.edge_kind.into(),
            precision: neighbor.precision.into(),
            coverage: neighbor.coverage.into(),
            language: neighbor.language,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryBlastRadiusEntryResponse {
    pub key: String,
    pub node_kind: RepositoryDependencyNodeKind,
    pub depth: usize,
    pub via_precision: RepositoryDependencyEdgePrecision,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryBlastRadiusResponse {
    pub entries: Vec<RepositoryBlastRadiusEntryResponse>,
    pub truncated: bool,
    pub total_visited: usize,
    pub max_depth: usize,
}

impl From<BlastRadius> for RepositoryBlastRadiusResponse {
    fn from(radius: BlastRadius) -> Self {
        Self {
            entries: radius
                .entries
                .into_iter()
                .map(|entry| RepositoryBlastRadiusEntryResponse {
                    key: entry.key,
                    node_kind: entry.node_kind.into(),
                    depth: entry.depth,
                    via_precision: entry.via_precision.into(),
                })
                .collect(),
            truncated: radius.truncated,
            total_visited: radius.total_visited,
            max_depth: radius.max_depth,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryFileDependencyDetailResponse {
    pub path: String,
    pub coverage: RepositoryDependencyNodeCoverage,
    pub language: Option<String>,
    pub direct_dependencies: Vec<RepositoryDependencyNeighborResponse>,
    pub direct_dependents: Vec<RepositoryDependencyNeighborResponse>,
    pub blast_radius: RepositoryBlastRadiusResponse,
    pub gaps: Vec<RepositoryDependencyGapResponse>,
}

impl From<FileDependencyMap> for RepositoryFileDependencyDetailResponse {
    fn from(map: FileDependencyMap) -> Self {
        Self {
            path: map.path,
            coverage: map.coverage.into(),
            language: map.language,
            direct_dependencies: map
                .direct_dependencies
                .into_iter()
                .map(Into::into)
                .collect(),
            direct_dependents: map.direct_dependents.into_iter().map(Into::into).collect(),
            blast_radius: map.blast_radius.into(),
            gaps: map.gaps.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryFileDependencyMapResponse {
    pub status: RepositoryDependencyCheckStatus,
    pub commit_oid: Option<String>,
    pub file: Option<RepositoryFileDependencyDetailResponse>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryViewFileDependencyMapResponse {
    pub view: ViewId,
    pub status: RepositoryDependencyCheckStatus,
    pub file: Option<RepositoryFileDependencyDetailResponse>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryViewSafeFlowResponse {
    pub target_label: ViewId,
    pub edge_count: usize,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryViewClosureColumnResponse {
    pub id: ViewId,
    pub name: String,
    pub anyone: bool,
    pub file_count: usize,
    pub broken_edge_count: usize,
    pub safe_flows: Vec<RepositoryViewSafeFlowResponse>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryViewClosureCellResponse {
    pub source_label: ViewId,
    pub target_label: ViewId,
    pub edge_count: usize,
    pub crossing: bool,
    pub exposed_views: Vec<ViewId>,
    pub severity: Option<RepositoryDependencyCrossingSeverity>,
    pub sample_edges: Vec<RepositoryDependencyFindingResponse>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryViewClosureMatrixDetailResponse {
    pub commit_oid: String,
    pub views: Vec<RepositoryViewClosureColumnResponse>,
    pub cells: Vec<RepositoryViewClosureCellResponse>,
    pub total_confirmed_edges: usize,
    pub total_crossings: usize,
    pub analyzed_file_count: usize,
    pub unsupported_file_count: usize,
    pub languages: Vec<String>,
    pub gaps: Vec<RepositoryDependencyGapResponse>,
}

impl From<ViewClosureMatrix> for RepositoryViewClosureMatrixDetailResponse {
    fn from(matrix: ViewClosureMatrix) -> Self {
        Self {
            commit_oid: matrix.commit_oid,
            views: matrix
                .views
                .into_iter()
                .map(|column| RepositoryViewClosureColumnResponse {
                    id: column.id.into(),
                    name: column.name,
                    anyone: column.anyone,
                    file_count: column.file_count,
                    broken_edge_count: column.broken_edge_count,
                    safe_flows: column
                        .safe_flows
                        .into_iter()
                        .map(|flow| RepositoryViewSafeFlowResponse {
                            target_label: flow.target_label.into(),
                            edge_count: flow.edge_count,
                        })
                        .collect(),
                })
                .collect(),
            cells: matrix
                .cells
                .into_iter()
                .map(|cell| RepositoryViewClosureCellResponse {
                    source_label: cell.source_label.into(),
                    target_label: cell.target_label.into(),
                    edge_count: cell.edge_count,
                    crossing: cell.crossing,
                    exposed_views: cell.exposed_views.into_iter().map(Into::into).collect(),
                    severity: cell.severity.map(Into::into),
                    sample_edges: cell.sample_edges.into_iter().map(Into::into).collect(),
                })
                .collect(),
            total_confirmed_edges: matrix.total_confirmed_edges,
            total_crossings: matrix.total_crossings,
            analyzed_file_count: matrix.analyzed_file_count,
            unsupported_file_count: matrix.unsupported_file_count,
            languages: matrix.languages,
            gaps: matrix
                .gaps
                .into_iter()
                .map(|gap| RepositoryDependencyGapResponse {
                    path: gap.path,
                    reason: gap.reason,
                })
                .collect(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RepositoryViewClosureMatrixResponse {
    pub status: RepositoryDependencyCheckStatus,
    pub matrix: Option<RepositoryViewClosureMatrixDetailResponse>,
    pub error: Option<String>,
}
