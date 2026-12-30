use crate::model::{EdgePrecision, GraphBuilder, GraphNode};
use scope_dependency_analyzer::{analyze_snapshot_remembering, file_memory::FileMemory};
use std::path::Path;

pub(crate) fn analyze(
    snapshot_root: &Path,
    manifest: Option<&Path>,
    memory: &FileMemory,
    graph: &mut GraphBuilder,
) -> Vec<String> {
    let output = analyze_snapshot_remembering(snapshot_root, manifest, memory);
    for file in &output.analyzed_files {
        graph.analyzed(file);
        graph.node(GraphNode::file(file));
    }
    for edge in &output.edges {
        let source = graph.node(GraphNode::file(&edge.source_path));
        let target = graph.node(GraphNode::file(&edge.target_path));
        graph.edge(&source, &target, edge.kind, EdgePrecision::Confirmed);
    }
    for gap in output.gaps {
        graph.gap(gap.path, gap.reason);
    }
    graph.extend_roots(output.discovered_roots);
    output.unsupported_files
}
