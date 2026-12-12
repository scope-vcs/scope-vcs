use crate::{ViewId, ZoneId};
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

contract_types! {
    #[derive(Eq, PartialEq)]
    pub struct RepositoryDependencyGapResponse: From<DependencyGap> {
        pub path: String,
        pub reason: String,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryDependencyFindingResponse: From<DependencyFinding> {
        pub source_path: String,
        pub target_path: String,
        pub source_label: ZoneId => into,
        pub target_label: ZoneId => into,
        pub exposed_views: Vec<ViewId> => into_vec,
        pub severity: RepositoryDependencyCrossingSeverity => into,
    }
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

contract_types! {
    #[derive(Eq, PartialEq)]
    pub struct RepositoryDependencyNeighborResponse: From<DependencyNeighbor> {
        pub key: String,
        pub node_kind: RepositoryDependencyNodeKind => into,
        pub edge_kind: RepositoryDependencyEdgeKind => into,
        pub precision: RepositoryDependencyEdgePrecision => into,
        pub coverage: RepositoryDependencyNodeCoverage => into,
        pub language: Option<String>,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryBlastRadiusEntryResponse {
        pub key: String,
        pub node_kind: RepositoryDependencyNodeKind,
        pub depth: usize,
        pub via_precision: RepositoryDependencyEdgePrecision,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryBlastRadiusResponse {
        pub entries: Vec<RepositoryBlastRadiusEntryResponse>,
        pub truncated: bool,
        pub total_visited: usize,
        pub max_depth: usize,
    }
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

contract_types! {
    #[derive(Eq, PartialEq)]
    pub struct RepositoryFileDependencyDetailResponse: From<FileDependencyMap> {
        pub path: String,
        pub coverage: RepositoryDependencyNodeCoverage => into,
        pub language: Option<String>,
        pub direct_dependencies: Vec<RepositoryDependencyNeighborResponse> => into_vec,
        pub direct_dependents: Vec<RepositoryDependencyNeighborResponse> => into_vec,
        pub blast_radius: RepositoryBlastRadiusResponse => into,
        pub gaps: Vec<RepositoryDependencyGapResponse> => into_vec,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryFileDependencyMapResponse {
        pub status: RepositoryDependencyCheckStatus,
        pub commit_oid: Option<String>,
        pub file: Option<RepositoryFileDependencyDetailResponse>,
        pub error: Option<String>,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryViewFileDependencyMapResponse {
        pub view: ViewId,
        pub status: RepositoryDependencyCheckStatus,
        pub file: Option<RepositoryFileDependencyDetailResponse>,
        pub error: Option<String>,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryViewSafeFlowResponse {
        pub target_label: ZoneId,
        pub edge_count: usize,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryViewClosureColumnResponse {
        pub id: ViewId,
        pub name: String,
        pub anyone: bool,
        pub file_count: usize,
        pub broken_edge_count: usize,
        pub safe_flows: Vec<RepositoryViewSafeFlowResponse>,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryViewClosureCellResponse {
        pub source_label: ZoneId,
        pub target_label: ZoneId,
        pub edge_count: usize,
        pub crossing: bool,
        pub exposed_views: Vec<ViewId>,
        pub severity: Option<RepositoryDependencyCrossingSeverity>,
        pub sample_edges: Vec<RepositoryDependencyFindingResponse>,
    }

    #[derive(Eq, PartialEq)]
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

contract_types! {
    #[derive(Eq, PartialEq)]
    pub struct RepositoryViewClosureMatrixResponse {
        pub status: RepositoryDependencyCheckStatus,
        pub matrix: Option<RepositoryViewClosureMatrixDetailResponse>,
        pub error: Option<String>,
    }
}
