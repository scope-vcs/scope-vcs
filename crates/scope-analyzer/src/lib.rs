mod graph;
mod js_ts;
pub mod model;
mod paths;
mod rust_cargo;
mod snapshot;

use model::{GraphBuilder, Language, PolyglotOutput};
use snapshot::Snapshot;
use std::path::Path;

pub fn analyze(
    snapshot_root: &Path,
    manifest: Option<&Path>,
    languages: &[Language],
) -> PolyglotOutput {
    let mut languages = languages.to_vec();
    languages.sort();
    languages.dedup();
    let mut graph = GraphBuilder::default();
    let mut unsupported_files = Vec::new();
    for language in &languages {
        match language {
            Language::Rust => match Snapshot::open(snapshot_root, manifest) {
                Ok(mut snapshot) => {
                    graph.extend_gaps(snapshot.take_gaps());
                    rust_cargo::analyze(&snapshot, &mut graph);
                }
                Err(reason) => graph.gap("", format!("Rust analysis did not run: {reason}")),
            },
            Language::JsTs => {
                unsupported_files = js_ts::analyze(snapshot_root, manifest, &mut graph);
            }
        }
    }
    if languages.contains(&Language::Rust) {
        unsupported_files.retain(|path| !path.ends_with(".rs"));
    }
    let analyzer_version = graph::extractor_versions(&languages).canonical_key();
    graph.finish(analyzer_version, languages, unsupported_files)
}
