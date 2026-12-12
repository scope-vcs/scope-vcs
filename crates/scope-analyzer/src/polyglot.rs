mod go;
mod go_assembly;
mod go_context;
mod go_embed;
mod go_manifest;
mod go_replace;
mod go_resolve;
mod go_semver;
mod go_source;
mod go_standard;
mod go_vendor;
mod path_refs;
mod python;
mod python_builtins;
mod python_exports;
mod python_expression_locals;
mod python_imports;
mod python_lexer;
mod python_loader_calls;
mod python_loader_flow;
mod python_loader_locals;
mod python_loader_scopes;
mod python_loader_sources;
mod python_loader_values;
mod python_loaders;
mod python_patterns;
mod python_roots;
mod python_sequences;
mod python_strings;
mod text;
mod types;

#[cfg(test)]
mod edge_budget_tests;
#[cfg(test)]
mod go_constraint_tests;
#[cfg(test)]
mod go_workspace_tests;
#[cfg(test)]
mod python_dynamic_import_tests;
#[cfg(test)]
mod python_export_tests;
#[cfg(test)]
mod tests;

use crate::{
    model::{GraphBuilder, GraphNode, Language},
    paths,
    snapshot::Snapshot,
};
use go::{analyze_go, is_go_input, is_go_size_limited_input};
use path_refs::{analyze_path_references, scans_path_references};
use python::{analyze_python, is_python_input};
use scope_domain::dependency_graph::{DependencyRoot, DependencyRootKind};
use std::collections::BTreeSet;
use types::{AdapterInputFile, AdapterResult, NodeKind};
#[cfg(test)]
use {
    crate::model::MAX_EDGES,
    types::{AdapterEdge, AdapterGap, EDGE_BUDGET_EXHAUSTED, EdgeKind, EdgePrecision},
};

const MAX_POLYGLOT_SOURCE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy)]
enum Adapter {
    Python,
    Go,
    PathRefs,
}

impl Adapter {
    fn for_language(language: Language) -> Option<Self> {
        match language {
            Language::Python => Some(Self::Python),
            Language::Go => Some(Self::Go),
            Language::PathRefs => Some(Self::PathRefs),
            Language::Rust | Language::JsTs => None,
        }
    }

    fn language(self) -> Language {
        match self {
            Self::Python => Language::Python,
            Self::Go => Language::Go,
            Self::PathRefs => Language::PathRefs,
        }
    }

    fn accepts(self, path: &str) -> bool {
        match self {
            Self::Python => is_python_input(path),
            Self::Go => is_go_input(path),
            Self::PathRefs => scans_path_references(path),
        }
    }

    fn run(
        self,
        files: &[AdapterInputFile],
        tracked_paths: &BTreeSet<String>,
        edge_budget: usize,
    ) -> AdapterResult {
        match self {
            Self::Python => analyze_python(files, tracked_paths, edge_budget),
            Self::Go => analyze_go(files, tracked_paths, edge_budget),
            Self::PathRefs => analyze_path_references(files, tracked_paths, edge_budget),
        }
    }

    fn external_id(self, key: &str) -> String {
        match self {
            Self::Python => format!("py-external:{key}"),
            Self::Go => format!("go-external:{key}"),
            Self::PathRefs => format!("path-external:{key}"),
        }
    }
}

pub(crate) fn analyze(snapshot: &Snapshot, languages: &[Language], graph: &mut GraphBuilder) {
    let adapters = languages
        .iter()
        .filter_map(|language| Adapter::for_language(*language))
        .collect::<Vec<_>>();
    if adapters.is_empty() {
        return;
    }
    let tracked_paths = snapshot
        .paths()
        .map(ToOwned::to_owned)
        .collect::<BTreeSet<_>>();
    let files = input_files(
        snapshot,
        &adapters,
        &tracked_paths,
        graph,
        MAX_POLYGLOT_SOURCE_BYTES,
    );
    for adapter in adapters {
        let result = adapter.run(&files, &tracked_paths, graph.remaining_edges());
        record(graph, adapter, result);
    }
}

fn input_files(
    snapshot: &Snapshot,
    adapters: &[Adapter],
    tracked_paths: &BTreeSet<String>,
    graph: &mut GraphBuilder,
    source_budget: usize,
) -> Vec<AdapterInputFile> {
    let mut retained = 0_usize;
    let mut exhausted = false;
    let mut files = Vec::new();
    for path in tracked_paths
        .iter()
        .filter(|path| adapters.iter().any(|adapter| adapter.accepts(path)))
    {
        if exhausted {
            break;
        }
        match snapshot.read(path) {
            Ok(content) if retained.saturating_add(content.len()) > source_budget => {
                exhausted = true;
            }
            Ok(content) => {
                retained += content.len();
                files.push(AdapterInputFile {
                    path: path.clone(),
                    content: Some(content),
                });
            }
            Err(_) if is_go_size_limited_input(path) => files.push(AdapterInputFile {
                path: path.clone(),
                content: None,
            }),
            Err(reason) => graph.gap(path.as_str(), reason),
        }
    }
    if exhausted {
        graph.gap(
            "",
            format!(
                "Python, Go, and path-reference analysis stopped reading sources after {source_budget} bytes; later files were not analyzed."
            ),
        );
    }
    files
}

fn record(graph: &mut GraphBuilder, adapter: Adapter, result: AdapterResult) {
    for path in &result.analyzed_files {
        graph.analyzed(path);
        graph.node(GraphNode::file(path));
    }
    for node in &result.nodes {
        graph.node(graph_node(adapter, node.kind, &node.key));
    }
    for edge in &result.edges {
        let source = graph.node(graph_node(adapter, edge.source_kind, &edge.source_key));
        let target = graph.node(graph_node(adapter, edge.target_kind, &edge.target_key));
        graph.edge(&source, &target, edge.kind, edge.precision);
    }
    for gap in result.gaps {
        graph.gap(gap.path, gap.reason);
    }
    graph.extend_roots(result.entries.into_iter().map(|entry| {
        DependencyRoot::new(entry.path, DependencyRootKind::PackageEntry, entry.source)
    }));
}

fn graph_node(adapter: Adapter, kind: NodeKind, key: &str) -> GraphNode {
    match kind {
        NodeKind::File => GraphNode::file(key),
        NodeKind::Package => GraphNode::package(
            key.to_owned(),
            key.split_once(':').map_or(key, |(_, name)| name),
            adapter.language(),
        ),
        NodeKind::External => {
            GraphNode::external(adapter.external_id(key), key, adapter.language())
        }
    }
}
