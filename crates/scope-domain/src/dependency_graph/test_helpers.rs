use super::*;

pub(crate) type EdgeSpec<'a> = (
    &'a str,
    &'a str,
    DependencyEdgeKind,
    DependencyEdgePrecision,
);

pub(crate) fn file(path: &str, coverage: DependencyNodeCoverage) -> DependencyGraphNodeInput {
    DependencyGraphNodeInput {
        kind: DependencyNodeKind::File,
        key: path.into(),
        language: None,
        coverage,
    }
}

pub(crate) fn edge(
    source: &str,
    target: &str,
    kind: DependencyEdgeKind,
    precision: DependencyEdgePrecision,
) -> DependencyGraphEdgeInput {
    DependencyGraphEdgeInput {
        source_kind: DependencyNodeKind::File,
        source_key: source.into(),
        target_kind: DependencyNodeKind::File,
        target_key: target.into(),
        kind,
        precision,
    }
}

pub(crate) fn package_edge(source: &str, package: &str) -> DependencyGraphEdgeInput {
    DependencyGraphEdgeInput {
        target_kind: DependencyNodeKind::Package,
        ..edge(
            source,
            package,
            DependencyEdgeKind::Import,
            DependencyEdgePrecision::Confirmed,
        )
    }
}

pub(crate) fn graph_of(
    nodes: Vec<DependencyGraphNodeInput>,
    edges: Vec<DependencyGraphEdgeInput>,
) -> DependencyGraph {
    let versions = ExtractorVersions::js_ts_default();
    DependencyGraph::from_parts("head", versions, nodes, edges, Vec::new())
}

pub(crate) fn graph(
    files: &[(&str, DependencyNodeCoverage)],
    edges: &[EdgeSpec<'_>],
) -> DependencyGraph {
    graph_of(
        files
            .iter()
            .map(|(path, coverage)| file(path, *coverage))
            .collect(),
        edges
            .iter()
            .map(|(source, target, kind, precision)| edge(source, target, *kind, *precision))
            .collect(),
    )
}
