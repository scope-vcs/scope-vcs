use super::{DependencyEdgePrecision, DependencyGraph, DependencyNodeKind};
use crate::{
    dependency_analysis::{
        DependencyAnalysisError, DependencyCheckStatus, DependencyEdgeKind, dependency_scope_path,
    },
    repo_config::RepoConfig,
    views::{ViewId, Views},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use thiserror::Error;

pub const MAX_DEPENDENCY_ERROR_CHARS: usize = 2_000;

pub fn bounded_dependency_error(error: &str) -> String {
    let error = error
        .trim()
        .chars()
        .take(MAX_DEPENDENCY_ERROR_CHARS)
        .collect::<String>();
    if error.is_empty() {
        "dependency analysis failed without a diagnostic".into()
    } else {
        error
    }
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum ViewProjectionError {
    #[error("the full view dependency graph is not a view projection")]
    FullViewTarget,
    #[error("only a failed view projection can be a terminal failure")]
    TerminalFailureWithoutFailure,
    #[error("a ready view projection requires a graph")]
    ReadyWithoutGraph,
    #[error("a failed view projection cannot store a graph")]
    FailureWithGraph,
    #[error("only a failed view projection can carry an error")]
    ErrorWithoutFailure,
    #[error("view dependency graph identity does not match its projection")]
    GraphIdentityMismatch,
    #[error("unknown dependency view job status {0}")]
    UnknownJobState(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ViewProjectionJobState {
    Pending,
    Ready,
    Failed,
    TerminalFailure,
    Unsupported,
}

impl ViewProjectionJobState {
    pub fn from_outcome(
        status: DependencyCheckStatus,
        terminal_failure: bool,
    ) -> Result<Self, ViewProjectionError> {
        match (status, terminal_failure) {
            (DependencyCheckStatus::Pending | DependencyCheckStatus::Updating, false) => {
                Ok(Self::Pending)
            }
            (DependencyCheckStatus::Ready, false) => Ok(Self::Ready),
            (DependencyCheckStatus::Unsupported, false) => Ok(Self::Unsupported),
            (DependencyCheckStatus::Failed, false) => Ok(Self::Failed),
            (DependencyCheckStatus::Failed, true) => Ok(Self::TerminalFailure),
            (
                DependencyCheckStatus::Pending
                | DependencyCheckStatus::Updating
                | DependencyCheckStatus::Ready
                | DependencyCheckStatus::Unsupported,
                true,
            ) => Err(ViewProjectionError::TerminalFailureWithoutFailure),
        }
    }

    pub fn parse(value: &str) -> Result<Self, ViewProjectionError> {
        match value {
            "pending" => Ok(Self::Pending),
            "ready" => Ok(Self::Ready),
            "failed" => Ok(Self::Failed),
            "terminal_failure" => Ok(Self::TerminalFailure),
            "unsupported" => Ok(Self::Unsupported),
            other => Err(ViewProjectionError::UnknownJobState(other.into())),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Ready => "ready",
            Self::Failed => "failed",
            Self::TerminalFailure => "terminal_failure",
            Self::Unsupported => "unsupported",
        }
    }

    pub fn is_failure(self) -> bool {
        matches!(self, Self::Failed | Self::TerminalFailure)
    }

    pub fn is_settled(self) -> bool {
        matches!(
            self,
            Self::Ready | Self::Unsupported | Self::TerminalFailure
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ViewProjectionOutcome<'a> {
    pub status: DependencyCheckStatus,
    pub terminal_failure: bool,
    pub error: Option<&'a str>,
    pub graph: Option<&'a DependencyGraph>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ViewProjectionGraphIdentity<'a> {
    pub head_oid: &'a str,
    pub extractor_versions_key: &'a str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedViewProjectionWrite {
    state: ViewProjectionJobState,
    error: Option<String>,
}

impl ValidatedViewProjectionWrite {
    pub fn validate(
        outcome: ViewProjectionOutcome<'_>,
        identity: ViewProjectionGraphIdentity<'_>,
    ) -> Result<Self, ViewProjectionError> {
        let state = ViewProjectionJobState::from_outcome(outcome.status, outcome.terminal_failure)?;
        if state == ViewProjectionJobState::Ready && outcome.graph.is_none() {
            return Err(ViewProjectionError::ReadyWithoutGraph);
        }
        if state.is_failure() && outcome.graph.is_some() {
            return Err(ViewProjectionError::FailureWithGraph);
        }
        if !state.is_failure() && outcome.error.is_some() {
            return Err(ViewProjectionError::ErrorWithoutFailure);
        }
        if outcome.graph.is_some_and(|graph| {
            graph.commit_oid != identity.head_oid
                || graph.extractor_versions.canonical_key() != identity.extractor_versions_key
        }) {
            return Err(ViewProjectionError::GraphIdentityMismatch);
        }
        let error = state
            .is_failure()
            .then(|| bounded_dependency_error(outcome.error.unwrap_or_default()));
        Ok(Self { state, error })
    }

    pub fn state(&self) -> ViewProjectionJobState {
        self.state
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ViewProjectionTarget {
    Current,
    Stale,
}

pub fn view_projection_target(
    views: &Views,
    view_id: &ViewId,
    revision_is_current: bool,
) -> Result<ViewProjectionTarget, ViewProjectionError> {
    if views.is_full(view_id) {
        return Err(ViewProjectionError::FullViewTarget);
    }
    if revision_is_current && views.get(view_id).is_some() {
        Ok(ViewProjectionTarget::Current)
    } else {
        Ok(ViewProjectionTarget::Stale)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ViewProjectionJob<'a> {
    pub state: ViewProjectionJobState,
    pub revision_is_current: bool,
    pub view_manifest_hash: &'a str,
    pub head_oid: &'a str,
    pub last_error: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RetainedViewGraph<'a> {
    pub view_manifest_hash: &'a str,
    pub head_oid: &'a str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedViewProjectionStatus {
    pub status: DependencyCheckStatus,
    pub error: Option<String>,
}

pub fn resolve_view_projection_status(
    job: Option<ViewProjectionJob<'_>>,
    retained: Option<RetainedViewGraph<'_>>,
) -> ResolvedViewProjectionStatus {
    let waiting = ResolvedViewProjectionStatus {
        status: if retained.is_some() {
            DependencyCheckStatus::Updating
        } else {
            DependencyCheckStatus::Pending
        },
        error: None,
    };
    let Some(job) = job.filter(|job| job.revision_is_current) else {
        return waiting;
    };
    let settled = |status| ResolvedViewProjectionStatus {
        status,
        error: None,
    };
    match job.state {
        ViewProjectionJobState::Failed | ViewProjectionJobState::TerminalFailure => {
            ResolvedViewProjectionStatus {
                status: DependencyCheckStatus::Failed,
                error: job.last_error.map(str::to_string),
            }
        }
        ViewProjectionJobState::Unsupported => settled(DependencyCheckStatus::Unsupported),
        ViewProjectionJobState::Ready
            if retained.is_some_and(|graph| {
                graph.view_manifest_hash == job.view_manifest_hash && graph.head_oid == job.head_oid
            }) =>
        {
            settled(DependencyCheckStatus::Ready)
        }
        ViewProjectionJobState::Ready | ViewProjectionJobState::Pending => waiting,
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct DivergentResolution {
    pub view_id: ViewId,
    pub source_path: String,
    pub full_target: Option<String>,
    pub projected_target: Option<String>,
    pub edge_kind: DependencyEdgeKind,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ViewProjectionSummary {
    pub view_id: ViewId,
    pub view_name: String,
    pub status: DependencyCheckStatus,
    pub view_manifest_hash: Option<String>,
    pub node_count: usize,
    pub edge_count: usize,
    pub gap_count: usize,
    pub comparison_available: bool,
    pub divergent_resolutions: Vec<DivergentResolution>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BlobExtractionEntry {
    pub blob_oid: String,
    pub extractor_version: String,
    pub payload: serde_json::Value,
}

type ConfirmedEdge<'a> = (&'a str, &'a str, DependencyEdgeKind);

#[derive(Default)]
struct SourceDivergence<'a> {
    lost_targets: Vec<&'a str>,
    extra_targets: Vec<&'a str>,
}

pub fn compare_matching_view_projection(
    full_graph: Option<&DependencyGraph>,
    view_graph: Option<&DependencyGraph>,
    config: &RepoConfig,
    view_id: &ViewId,
) -> Result<Option<Vec<DivergentResolution>>, DependencyAnalysisError> {
    match (full_graph, view_graph) {
        (Some(full), Some(view)) if full.commit_oid == view.commit_oid => {
            compare_view_projection(full, view, config, view_id).map(Some)
        }
        _ => Ok(None),
    }
}

pub fn compare_view_projection(
    full_graph: &DependencyGraph,
    view_graph: &DependencyGraph,
    config: &RepoConfig,
    view_id: &ViewId,
) -> Result<Vec<DivergentResolution>, DependencyAnalysisError> {
    if config.views().get(view_id).is_none() {
        return Err(DependencyAnalysisError::UnknownView(view_id.clone()));
    }
    let full_edges = full_graph.confirmed_file_edges();
    let view_edges = view_graph.confirmed_file_edges();
    let mut visibility = ViewVisibility::new(config, view_id);
    let mut sources = BTreeMap::<(&str, DependencyEdgeKind), SourceDivergence<'_>>::new();
    for &(source, target, kind) in full_edges.difference(&view_edges) {
        if visibility.shows(source)? && visibility.shows(target)? {
            sources
                .entry((source, kind))
                .or_default()
                .lost_targets
                .push(target);
        }
    }
    for &(source, target, kind) in view_edges.difference(&full_edges) {
        sources
            .entry((source, kind))
            .or_default()
            .extra_targets
            .push(target);
    }
    let divergence =
        |source: &str, full: Option<&str>, projected: Option<&str>, kind| DivergentResolution {
            view_id: view_id.clone(),
            source_path: source.to_string(),
            full_target: full.map(str::to_string),
            projected_target: projected.map(str::to_string),
            edge_kind: kind,
        };
    let mut divergences = Vec::new();
    for ((source, kind), targets) in sources {
        if let ([lost], [extra]) = (
            targets.lost_targets.as_slice(),
            targets.extra_targets.as_slice(),
        ) {
            divergences.push(divergence(source, Some(lost), Some(extra), kind));
            continue;
        }
        for lost in targets.lost_targets {
            divergences.push(divergence(source, Some(lost), None, kind));
        }
        for extra in targets.extra_targets {
            divergences.push(divergence(source, None, Some(extra), kind));
        }
    }
    divergences.sort();
    Ok(divergences)
}

struct ViewVisibility<'a> {
    config: &'a RepoConfig,
    view_id: &'a ViewId,
    known: HashMap<String, bool>,
}

impl<'a> ViewVisibility<'a> {
    fn new(config: &'a RepoConfig, view_id: &'a ViewId) -> Self {
        Self {
            config,
            view_id,
            known: HashMap::new(),
        }
    }

    fn shows(&mut self, path: &str) -> Result<bool, DependencyAnalysisError> {
        if let Some(visible) = self.known.get(path) {
            return Ok(*visible);
        }
        let scope_path = dependency_scope_path(path)?;
        let label = self.config.label_for_path(&scope_path);
        let visible = self.config.views().shows(self.view_id, &scope_path, &label);
        self.known.insert(path.to_string(), visible);
        Ok(visible)
    }
}

impl DependencyGraph {
    fn confirmed_file_edges(&self) -> BTreeSet<ConfirmedEdge<'_>> {
        let mut edges = BTreeSet::new();
        for (source, node) in self.nodes.iter().enumerate() {
            if node.kind != DependencyNodeKind::File {
                continue;
            }
            for edge in self.forward_range(source) {
                let target = &self.nodes[self.forward_targets[edge] as usize];
                if self.forward_precisions[edge] == DependencyEdgePrecision::Confirmed
                    && target.kind == DependencyNodeKind::File
                {
                    edges.insert((
                        node.key.as_str(),
                        target.key.as_str(),
                        self.forward_kinds[edge],
                    ));
                }
            }
        }
        edges
    }
}
