use crate::{
    RepositoryDependencyCheckStatus, RepositoryDependencyEdgeKind,
    RepositoryDependencyEdgePrecision, RepositoryDependencyFindingResponse,
    RepositoryDependencyNodeKind, RepositoryViewClosureMatrixDetailResponse, ViewId, ZoneId,
};
use scope_domain::dependency_graph::{
    DependencyGraphDiff, DependencyGraphEdgeInput, DependencyRoot,
    DependencyRootKind as DomainDependencyRootKind, DivergentResolution, FileReachabilityEntry,
    FileReachabilityStatus as DomainFileReachabilityStatus,
    ReachabilityProfile as DomainReachabilityProfile, RepositoryReachability,
    ViewProjectionSummary, VisibilityMove, VisibilityWhatIfResult,
};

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

contract_types! {
    #[derive(Eq, PartialEq)]
    pub struct RepositoryDependencyRootResponse: From<DependencyRoot> {
        pub path: String,
        pub kind: RepositoryDependencyRootKind => into,
        pub source: String,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryFileReachabilityEntryResponse: From<FileReachabilityEntry> {
        pub path: String,
        pub status: RepositoryFileReachabilityStatus => into,
        pub witness_path: Vec<String>,
        pub witness_omitted_count: usize,
        pub root: Option<RepositoryDependencyRootResponse> => into_option,
        pub reasons: Vec<String>,
        pub excluded_generated_or_vendored: bool,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryDependencyReachabilityDetailResponse: From<RepositoryReachability> {
        pub commit_oid: String,
        pub profile: RepositoryReachabilityProfile => into,
        pub roots: Vec<RepositoryDependencyRootResponse> => into_vec,
        pub entries: Vec<RepositoryFileReachabilityEntryResponse> => into_vec,
        pub reachable_count: usize,
        pub no_known_references_count: usize,
        pub unknown_count: usize,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryDependencyReachabilityResponse {
        pub status: RepositoryDependencyCheckStatus,
        pub reachability: Option<RepositoryDependencyReachabilityDetailResponse>,
        pub error: Option<String>,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryVisibilityMoveRequest {
        pub path: String,
        pub target_zone: ZoneId,
    }
}

impl From<RepositoryVisibilityMoveRequest> for VisibilityMove {
    fn from(request: RepositoryVisibilityMoveRequest) -> Self {
        Self {
            path: request.path,
            target_zone: request.target_zone.into(),
        }
    }
}

contract_types! {
    #[derive(Eq, PartialEq)]
    pub struct RepositoryVisibilityWhatIfRequest {
        pub moves: Vec<RepositoryVisibilityMoveRequest>,
    }
}

impl RepositoryVisibilityWhatIfRequest {
    pub fn into_moves(self) -> Vec<VisibilityMove> {
        self.moves.into_iter().map(Into::into).collect()
    }
}

contract_types! {
    #[derive(Eq, PartialEq)]
    pub struct RepositoryVisibilityWhatIfDetailResponse: From<VisibilityWhatIfResult> {
        pub commit_oid: String,
        pub before_crossing_count: usize,
        pub after_crossing_count: usize,
        pub before_anyone_count: usize,
        pub after_anyone_count: usize,
        pub introduced_crossing_count: usize,
        pub resolved_crossing_count: usize,
        pub introduced_crossings: Vec<RepositoryDependencyFindingResponse> => into_vec,
        pub resolved_crossings: Vec<RepositoryDependencyFindingResponse> => into_vec,
        pub after_matrix: RepositoryViewClosureMatrixDetailResponse => into,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryVisibilityWhatIfResponse {
        pub status: RepositoryDependencyCheckStatus,
        pub what_if: Option<RepositoryVisibilityWhatIfDetailResponse>,
        pub error: Option<String>,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryDependencyDiffEdgeResponse: From<DependencyGraphEdgeInput> {
        pub source_kind: RepositoryDependencyNodeKind => into,
        pub source_key: String,
        pub target_kind: RepositoryDependencyNodeKind => into,
        pub target_key: String,
        pub kind: RepositoryDependencyEdgeKind => into,
        pub precision: RepositoryDependencyEdgePrecision => into,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryRequestDependencyDiffDetailResponse: From<DependencyGraphDiff> {
        pub base_commit_oid: String,
        pub head_commit_oid: String,
        pub added_edges: Vec<RepositoryDependencyDiffEdgeResponse> => into_vec,
        pub removed_edges: Vec<RepositoryDependencyDiffEdgeResponse> => into_vec,
        pub added_edge_count: usize,
        pub removed_edge_count: usize,
        pub new_crossing_count: usize,
        pub resolved_crossing_count: usize,
        pub new_crossings: Vec<RepositoryDependencyFindingResponse> => into_vec,
        pub resolved_crossings: Vec<RepositoryDependencyFindingResponse> => into_vec,
        pub newly_unreferenced_files: Vec<String>,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryRequestDependencyDiffResponse {
        pub status: RepositoryDependencyCheckStatus,
        pub diff: Option<RepositoryRequestDependencyDiffDetailResponse>,
        pub error: Option<String>,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryDivergentResolutionResponse: From<DivergentResolution> {
        pub view_id: ViewId => into,
        pub source_path: String,
        pub full_target: Option<String>,
        pub projected_target: Option<String>,
        pub edge_kind: RepositoryDependencyEdgeKind => into,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryViewProjectionSummaryResponse: From<ViewProjectionSummary> {
        pub view_id: ViewId => into,
        pub view_name: String,
        pub status: RepositoryDependencyCheckStatus => into,
        pub view_manifest_hash: Option<String>,
        pub node_count: usize,
        pub edge_count: usize,
        pub gap_count: usize,
        pub comparison_available: bool,
        pub divergent_resolutions: Vec<RepositoryDivergentResolutionResponse> => into_vec,
        pub error: Option<String>,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepositoryDependencyProjectionsResponse {
        pub status: RepositoryDependencyCheckStatus,
        pub commit_oid: Option<String>,
        pub projections: Vec<RepositoryViewProjectionSummaryResponse>,
        pub error: Option<String>,
    }
}
