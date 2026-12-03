use super::{DependencyEdgePrecision, DependencyGraph, DependencyNodeKind};
use crate::{
    dependency_analysis::{
        DependencyAnalysisError, DependencyCheckStatus, DependencyEdgeKind, dependency_scope_path,
    },
    repo_config::RepoConfig,
    views::ViewId,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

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
    let mut matched = BTreeSet::<ConfirmedEdge<'_>>::new();
    let mut divergences = Vec::new();
    let divergence =
        |source: &str, full: Option<&str>, projected: Option<&str>, kind| DivergentResolution {
            view_id: view_id.clone(),
            source_path: source.to_string(),
            full_target: full.map(str::to_string),
            projected_target: projected.map(str::to_string),
            edge_kind: kind,
        };
    for &(source, target, kind) in &full_edges {
        if view_edges.contains(&(source, target, kind))
            || !visibility.shows(source)?
            || !visibility.shows(target)?
        {
            continue;
        }
        let redirected = view_edges
            .range((source, "", kind)..)
            .take_while(|(other_source, _, _)| *other_source == source)
            .filter(|&&(_, other_target, other_kind)| {
                other_kind == kind && !full_edges.contains(&(source, other_target, kind))
            })
            .copied()
            .collect::<Vec<_>>();
        if redirected.is_empty() {
            divergences.push(divergence(source, Some(target), None, kind));
        }
        for edge in redirected {
            divergences.push(divergence(source, Some(target), Some(edge.1), kind));
            matched.insert(edge);
        }
    }
    for &edge in &view_edges {
        let (source, target, kind) = edge;
        if !matched.contains(&edge) && !full_edges.contains(&edge) {
            divergences.push(divergence(source, None, Some(target), kind));
        }
    }
    divergences.sort();
    divergences.dedup();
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
