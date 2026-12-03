use super::snapshot::Snapshot;
use scope_dependency_analyzer::MANIFEST_FLAG;
use scope_domain::{
    dependency_analysis::{
        AnalyzerOutput, DependencyGap, ExtractorVersions, StoredDependencyAnalysis,
    },
    dependency_graph::DependencyGraph,
};
use scope_git_process::ProcessCancellation;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(not(test))]
const SCOPE_ANALYZER_BIN_ENV: &str = "SCOPE_ANALYZER_BIN";
const SCOPE_ANALYZER_BINARY: &str = "scope-analyzer";
const POLYGLOT_LANGUAGES: &str = "js-ts,rust,python,go,path-refs";
const POLYGLOT_FAILURE_GAP: &str = "Rust, Python, Go, and path reference dependency analysis did not finish, so only JavaScript and TypeScript dependencies are shown.";

pub(super) struct SnapshotAnalysis {
    pub(super) output: AnalyzerOutput,
    pub(super) graph: DependencyGraph,
}

pub(super) fn analyze_snapshot(
    snapshot: &Snapshot,
    commit_oid: &str,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<SnapshotAnalysis> {
    let output = run_analyzer(snapshot, cancellation)?;
    let graph = match run_polyglot_graph(snapshot, commit_oid, cancellation) {
        Ok(Some(graph)) => graph,
        Ok(None) => js_ts_graph(commit_oid, &output, None)?,
        Err(error) if cancellation.is_cancelled() => return Err(error),
        Err(error) => {
            tracing::warn!(%error, "polyglot dependency analysis failed");
            js_ts_graph(commit_oid, &output, Some(POLYGLOT_FAILURE_GAP))?
        }
    };
    Ok(SnapshotAnalysis { output, graph })
}

pub(super) fn active_extractor_versions() -> ExtractorVersions {
    if polyglot_available() {
        ExtractorVersions::polyglot_default()
    } else {
        ExtractorVersions::js_ts_default()
    }
}

#[cfg(not(test))]
fn polyglot_available() -> bool {
    locate_scope_analyzer_binary().is_some()
}

#[cfg(test)]
fn polyglot_available() -> bool {
    false
}

fn js_ts_graph(
    commit_oid: &str,
    output: &AnalyzerOutput,
    gap: Option<&str>,
) -> anyhow::Result<DependencyGraph> {
    let mut analysis = StoredDependencyAnalysis::from_output(commit_oid, output.clone())?;
    analysis.gaps.extend(gap.map(|reason| DependencyGap {
        path: ".".into(),
        reason: reason.into(),
    }));
    Ok(DependencyGraph::from_analysis(&analysis))
}

#[cfg(not(test))]
fn locate_scope_analyzer_binary() -> Option<PathBuf> {
    scope_analyzer_binary(
        std::env::var_os(SCOPE_ANALYZER_BIN_ENV),
        std::env::current_exe().ok(),
    )
}

fn scope_analyzer_binary(
    configured: Option<OsString>,
    current_exe: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(configured) = configured.filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(configured));
    }
    let sibling = current_exe?.parent()?.join(format!(
        "{SCOPE_ANALYZER_BINARY}{}",
        std::env::consts::EXE_SUFFIX
    ));
    sibling.is_file().then_some(sibling)
}

fn polyglot_command(binary: &Path, source: &Path, manifest: &Path, commit_oid: &str) -> Command {
    let mut command = Command::new(binary);
    command
        .env_clear()
        .arg(source)
        .arg(MANIFEST_FLAG)
        .arg(manifest)
        .args(["--commit", commit_oid, "--format", "graph"])
        .args(["--languages", POLYGLOT_LANGUAGES]);
    command
}

#[cfg(not(test))]
fn run_polyglot_graph(
    snapshot: &Snapshot,
    commit_oid: &str,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<Option<DependencyGraph>> {
    use scope_dependency_analyzer::MAX_OUTPUT_BYTES;
    use scope_git_process::{ProcessLimits, run_cancellable};

    let Some(binary) = locate_scope_analyzer_binary() else {
        return Ok(None);
    };
    let mut command = polyglot_command(&binary, &snapshot.source, &snapshot.manifest, commit_oid);
    let output = run_cancellable(
        &mut command,
        None,
        ProcessLimits::new(ANALYZER_TIMEOUT).with_max_stdout_bytes(MAX_OUTPUT_BYTES),
        "analyzing polyglot repository dependencies",
        cancellation,
    )?;
    if !output.status.success() {
        anyhow::bail!(
            "polyglot dependency analyzer failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    decode_polyglot_graph(&output.stdout, commit_oid).map(Some)
}

#[cfg(test)]
fn run_polyglot_graph(
    _snapshot: &Snapshot,
    _commit_oid: &str,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<Option<DependencyGraph>> {
    if cancellation.is_cancelled() {
        anyhow::bail!("dependency analysis was canceled");
    }
    Ok(None)
}

fn decode_polyglot_graph(stdout: &[u8], commit_oid: &str) -> anyhow::Result<DependencyGraph> {
    let graph = DependencyGraph::from_bytes(stdout)?;
    if graph.commit_oid != commit_oid {
        anyhow::bail!("polyglot dependency graph is for another commit");
    }
    if !graph.extractor_versions.includes_polyglot_extractor() {
        anyhow::bail!("polyglot dependency graph has no recognized polyglot extractor versions");
    }
    Ok(graph)
}

#[cfg(not(test))]
const ANALYZER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

#[cfg(not(test))]
fn run_analyzer(
    snapshot: &Snapshot,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<AnalyzerOutput> {
    use scope_dependency_analyzer::{ANALYZE_COMMAND, MAX_OUTPUT_BYTES};
    use scope_git_process::{ProcessLimits, run_cancellable};

    let mut command = Command::new(std::env::current_exe()?);
    command
        .env_clear()
        .arg(ANALYZE_COMMAND)
        .arg(&snapshot.source)
        .arg(MANIFEST_FLAG)
        .arg(&snapshot.manifest);
    let output = run_cancellable(
        &mut command,
        None,
        ProcessLimits::new(ANALYZER_TIMEOUT).with_max_stdout_bytes(MAX_OUTPUT_BYTES),
        "analyzing repository dependencies",
        cancellation,
    )?;
    if !output.status.success() {
        anyhow::bail!(
            "dependency analyzer failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}

#[cfg(test)]
fn run_analyzer(
    snapshot: &Snapshot,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<AnalyzerOutput> {
    if cancellation.is_cancelled() {
        anyhow::bail!("dependency analysis was canceled");
    }
    Ok(scope_dependency_analyzer::analyze_snapshot_with_manifest(
        &snapshot.source,
        &snapshot.manifest,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use scope_domain::dependency_analysis::{
        DEPENDENCY_ANALYZER_VERSION, GO_EXTRACTOR, GO_EXTRACTOR_VERSION, JS_TS_EXTRACTOR,
        PATH_REF_EXTRACTOR, PATH_REF_EXTRACTOR_VERSION, PYTHON_EXTRACTOR, PYTHON_EXTRACTOR_VERSION,
        RUST_EXTRACTOR, RUST_EXTRACTOR_VERSION,
    };
    use std::collections::BTreeMap;

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

    fn graph(commit_oid: &str, extractors: &[(&str, &str)]) -> Vec<u8> {
        DependencyGraph::from_parts(
            commit_oid,
            ExtractorVersions::from(
                extractors
                    .iter()
                    .map(|(name, version)| ((*name).to_string(), (*version).to_string()))
                    .collect::<BTreeMap<_, _>>(),
            ),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )
        .to_bytes()
        .unwrap()
    }

    #[test]
    fn configured_binary_wins_and_a_missing_sibling_means_no_polyglot_analysis() {
        let directory = tempfile::tempdir().unwrap();
        let api = directory.path().join("scope-vcs");
        assert_eq!(
            scope_analyzer_binary(Some("/opt/scope-analyzer".into()), Some(api.clone())),
            Some(PathBuf::from("/opt/scope-analyzer"))
        );
        assert_eq!(scope_analyzer_binary(None, Some(api.clone())), None);
        assert_eq!(scope_analyzer_binary(Some(OsString::new()), None), None);

        let sibling = directory.path().join(format!(
            "{SCOPE_ANALYZER_BINARY}{}",
            std::env::consts::EXE_SUFFIX
        ));
        std::fs::write(&sibling, b"").unwrap();
        assert_eq!(scope_analyzer_binary(None, Some(api)), Some(sibling));
    }

    #[test]
    fn the_polyglot_command_requests_a_graph_for_the_commit() {
        let command = polyglot_command(
            Path::new("/app/bin/scope-analyzer"),
            Path::new("/tmp/snapshot/source"),
            Path::new("/tmp/snapshot/manifest.json"),
            COMMIT,
        );
        assert_eq!(command.get_program(), "/app/bin/scope-analyzer");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "/tmp/snapshot/source",
                MANIFEST_FLAG,
                "/tmp/snapshot/manifest.json",
                "--commit",
                COMMIT,
                "--format",
                "graph",
                "--languages",
                "js-ts,rust,python,go,path-refs",
            ]
        );
    }

    #[test]
    fn requested_polyglot_languages_are_the_extractors_the_cache_key_expects() {
        let mut requested = POLYGLOT_LANGUAGES.split(',').collect::<Vec<_>>();
        requested.sort_unstable();
        assert_eq!(
            requested,
            ExtractorVersions::polyglot_default()
                .extractors()
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn polyglot_output_must_be_a_valid_graph_with_registered_extractors_for_the_commit() {
        let js_ts = (JS_TS_EXTRACTOR, DEPENDENCY_ANALYZER_VERSION);
        let rust = (RUST_EXTRACTOR, RUST_EXTRACTOR_VERSION);
        let python = (PYTHON_EXTRACTOR, PYTHON_EXTRACTOR_VERSION);
        let go = (GO_EXTRACTOR, GO_EXTRACTOR_VERSION);
        let path_refs = (PATH_REF_EXTRACTOR, PATH_REF_EXTRACTOR_VERSION);
        for extractors in [
            vec![js_ts, rust],
            vec![js_ts, rust, python, go, path_refs],
            vec![js_ts, python],
            vec![go, path_refs],
        ] {
            assert_eq!(
                decode_polyglot_graph(&graph(COMMIT, &extractors), COMMIT)
                    .unwrap()
                    .commit_oid,
                COMMIT
            );
        }
        assert!(decode_polyglot_graph(&graph(&"b".repeat(40), &[js_ts, rust]), COMMIT).is_err());
        assert!(decode_polyglot_graph(&graph(COMMIT, &[js_ts]), COMMIT).is_err());
        assert!(decode_polyglot_graph(&graph(COMMIT, &[js_ts, ("cobol", "1")]), COMMIT).is_err());
        assert!(decode_polyglot_graph(b"{}", COMMIT).is_err());
    }

    #[test]
    fn a_failed_polyglot_run_keeps_the_js_ts_graph_and_reports_a_gap() {
        let output = AnalyzerOutput {
            analyzer_version: DEPENDENCY_ANALYZER_VERSION.into(),
            analyzed_files: vec!["index.ts".into()],
            unsupported_files: Vec::new(),
            edges: Vec::new(),
            gaps: Vec::new(),
            discovered_roots: Vec::new(),
        };
        let graph = js_ts_graph(COMMIT, &output, Some(POLYGLOT_FAILURE_GAP)).unwrap();
        assert_eq!(graph.extractor_versions, ExtractorVersions::js_ts_default());
        assert_eq!(
            graph.gaps,
            [DependencyGap {
                path: ".".into(),
                reason: POLYGLOT_FAILURE_GAP.into(),
            }]
        );
    }
}
