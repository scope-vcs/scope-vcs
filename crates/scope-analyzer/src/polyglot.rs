use crate::{
    model::{EdgeKind, EdgePrecision, GraphBuilder, GraphNode, Language},
    snapshot::Snapshot,
};
use scope_domain::dependency_graph::{DependencyRoot, DependencyRootKind};
use scope_polyglot_adapters::{
    AdapterEdgeKind, AdapterEdgePrecision, AdapterInputFile, AdapterNodeKind, AdapterResult,
    analyze_go, analyze_path_references, analyze_python, is_go_input, is_go_size_limited_input,
    is_python_input, scans_path_references,
};
use std::collections::BTreeSet;

const MAX_POLYGLOT_SOURCE_BYTES: usize = 64 * 1024 * 1024;

struct Adapter {
    language: Language,
    external_prefix: &'static str,
    accepts: fn(&str) -> bool,
    run: fn(&[AdapterInputFile], &BTreeSet<String>, usize) -> AdapterResult,
}

const ADAPTERS: [Adapter; 3] = [
    Adapter {
        language: Language::Python,
        external_prefix: "py-external",
        accepts: is_python_input,
        run: analyze_python,
    },
    Adapter {
        language: Language::Go,
        external_prefix: "go-external",
        accepts: is_go_input,
        run: analyze_go,
    },
    Adapter {
        language: Language::PathRefs,
        external_prefix: "path-external",
        accepts: scans_path_references,
        run: analyze_path_references,
    },
];

pub(crate) fn analyze(snapshot: &Snapshot, languages: &[Language], graph: &mut GraphBuilder) {
    let adapters = ADAPTERS
        .iter()
        .filter(|adapter| languages.contains(&adapter.language))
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
        let result = (adapter.run)(&files, &tracked_paths, graph.remaining_edges());
        record(graph, adapter, result);
    }
}

fn input_files(
    snapshot: &Snapshot,
    adapters: &[&Adapter],
    tracked_paths: &BTreeSet<String>,
    graph: &mut GraphBuilder,
    source_budget: usize,
) -> Vec<AdapterInputFile> {
    let mut retained = 0_usize;
    let mut files = Vec::new();
    for path in tracked_paths
        .iter()
        .filter(|path| adapters.iter().any(|adapter| (adapter.accepts)(path)))
    {
        match snapshot.read(path) {
            Ok(content) if retained.saturating_add(content.len()) > source_budget => {
                graph.gap("", format!(
                    "Python, Go, and path-reference analysis stopped reading sources after {source_budget} bytes; later files were not analyzed."
                ));
                break;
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
    files
}

fn record(graph: &mut GraphBuilder, adapter: &Adapter, result: AdapterResult) {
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
        graph.edge(
            &source,
            &target,
            edge_kind(edge.kind),
            precision(edge.precision),
        );
    }
    for gap in result.gaps {
        graph.gap(gap.path, gap.reason);
    }
    graph.extend_roots(result.entries.into_iter().map(|entry| {
        DependencyRoot::new(entry.path, DependencyRootKind::PackageEntry, entry.source)
    }));
}

fn graph_node(adapter: &Adapter, kind: AdapterNodeKind, key: &str) -> GraphNode {
    match kind {
        AdapterNodeKind::File => GraphNode::file(key),
        AdapterNodeKind::Package => GraphNode::package(
            key.to_owned(),
            key.split_once(':').map_or(key, |(_, name)| name),
            adapter.language,
        ),
        AdapterNodeKind::External => GraphNode::external(
            format!("{}:{key}", adapter.external_prefix),
            key,
            adapter.language,
        ),
    }
}

fn edge_kind(kind: AdapterEdgeKind) -> EdgeKind {
    match kind {
        AdapterEdgeKind::Import => EdgeKind::Import,
        AdapterEdgeKind::PackageMember => EdgeKind::PackageMember,
        AdapterEdgeKind::ConfigReference => EdgeKind::ConfigReference,
        AdapterEdgeKind::ManifestDependency => EdgeKind::Dependency,
        AdapterEdgeKind::Include => EdgeKind::Include,
    }
}

fn precision(precision: AdapterEdgePrecision) -> EdgePrecision {
    match precision {
        AdapterEdgePrecision::Confirmed => EdgePrecision::Confirmed,
        AdapterEdgePrecision::Heuristic => EdgePrecision::Heuristic,
    }
}
