pub mod command;
mod graph;
mod js_ts;
pub mod model;
mod paths;
mod polyglot;
mod rust_cargo;
mod snapshot;

use model::{GraphBuilder, Language, PolyglotOutput};
use scope_dependency_analyzer::file_memory::FileMemory;
use snapshot::Snapshot;
use std::path::Path;

pub fn analyze(
    snapshot_root: &Path,
    manifest: Option<&Path>,
    languages: &[Language],
) -> PolyglotOutput {
    analyze_remembering(snapshot_root, manifest, languages, &FileMemory::default())
}

pub fn analyze_remembering(
    snapshot_root: &Path,
    manifest: Option<&Path>,
    languages: &[Language],
    memory: &FileMemory,
) -> PolyglotOutput {
    let mut languages = languages.to_vec();
    languages.sort();
    languages.dedup();
    let mut graph = GraphBuilder::default();
    let mut unsupported_files = Vec::new();
    if languages.contains(&Language::JsTs) {
        unsupported_files = js_ts::analyze(snapshot_root, manifest, memory, &mut graph);
    }
    if languages.iter().any(|language| language.reads_snapshot()) {
        match Snapshot::open(snapshot_root, manifest) {
            Ok(mut snapshot) => {
                snapshot.leave_out(memory.left_out());
                graph.extend_gaps(snapshot.take_gaps());
                if languages.contains(&Language::Rust) {
                    rust_cargo::analyze(&snapshot, memory, &mut graph);
                }
                polyglot::analyze(&snapshot, &languages, &mut graph);
            }
            Err(reason) => graph.gap(
                "",
                format!("Snapshot dependency analysis did not run: {reason}"),
            ),
        }
    }
    let analyzer_version = graph::extractor_versions(&languages).canonical_key();
    graph.finish(analyzer_version, languages, unsupported_files)
}
