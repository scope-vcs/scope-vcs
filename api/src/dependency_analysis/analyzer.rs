use super::snapshot::{DeterministicSnapshotError, Snapshot};
use scope_dependency_analyzer::{MANIFEST_FLAG, MAX_OUTPUT_BYTES, file_memory::FILE_MEMORY_FLAG};
use scope_domain::{
    dependency_analysis::{
        AnalyzerOutput, DependencyGap, ExtractorVersions, OVERSIZED_SETTINGS_GAP,
        POLYGLOT_FAILURE_GAP, StoredDependencyAnalysis,
    },
    dependency_graph::DependencyGraph,
};
use scope_git_process::{ProcessCancellation, ProcessLimits, run_cancellable};
#[cfg(not(test))]
use std::ffi::OsString;
use std::{
    fmt,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

#[cfg(not(test))]
const SCOPE_ANALYZER_BIN_ENV: &str = "SCOPE_ANALYZER_BIN";
const SCOPE_ANALYZER_BINARY: &str = "scope-analyzer";
const POLYGLOT_LANGUAGES: &str = "js-ts,rust,python,go,path-refs";
const ANALYZER_TIMEOUT: Duration = Duration::from_secs(120);
const CHANGED_FILES_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug)]
pub(super) struct KnownFilesMisled;

impl fmt::Display for KnownFilesMisled {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the analysis has to read every file again")
    }
}

impl std::error::Error for KnownFilesMisled {}

pub(super) fn analyze_snapshot(
    snapshot: &Snapshot,
    commit_oid: &str,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<DependencyGraph> {
    let graph = match run_polyglot_graph(snapshot, commit_oid, cancellation) {
        Ok(Some(graph)) => graph,
        Err(error) if cancellation.is_cancelled() => return Err(error),
        Ok(None) | Err(_) if snapshot.leaves_files_out => return Err(KnownFilesMisled.into()),
        Ok(None) => {
            let output = run_analyzer(snapshot, cancellation)?;
            js_ts_graph(commit_oid, &output, None)?
        }
        Err(error) => {
            tracing::warn!(%error, "polyglot dependency analysis failed");
            let output = run_analyzer(snapshot, cancellation)?;
            js_ts_graph(commit_oid, &output, Some(POLYGLOT_FAILURE_GAP))?
        }
    };
    if graph
        .gaps
        .iter()
        .any(|gap| gap.reason == OVERSIZED_SETTINGS_GAP)
    {
        return Err(DeterministicSnapshotError(OVERSIZED_SETTINGS_GAP.into()).into());
    }
    Ok(graph)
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
fn analyzer_for(_snapshot: &Snapshot) -> Option<PathBuf> {
    locate_scope_analyzer_binary()
}

#[cfg(test)]
fn analyzer_for(snapshot: &Snapshot) -> Option<PathBuf> {
    let scratch = snapshot.source.ancestors().nth(2)?;
    let stand_in = scratch.join(SCOPE_ANALYZER_BINARY);
    stand_in.is_file().then_some(stand_in)
}

#[cfg(not(test))]
fn locate_scope_analyzer_binary() -> Option<PathBuf> {
    scope_analyzer_binary(
        std::env::var_os(SCOPE_ANALYZER_BIN_ENV),
        std::env::current_exe().ok(),
    )
}

#[cfg(not(test))]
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

fn polyglot_command(binary: &Path, snapshot: &Snapshot, commit_oid: &str) -> Command {
    let mut command = Command::new(binary);
    command
        .env_clear()
        .arg(&snapshot.source)
        .arg(MANIFEST_FLAG)
        .arg(&snapshot.manifest)
        .args(["--commit", commit_oid, "--format", "graph"])
        .args(["--languages", POLYGLOT_LANGUAGES]);
    if let Some(file_memory) = &snapshot.file_memory {
        command.arg(FILE_MEMORY_FLAG).arg(file_memory);
    }
    command
}

fn run_polyglot_graph(
    snapshot: &Snapshot,
    commit_oid: &str,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<Option<DependencyGraph>> {
    let Some(binary) = analyzer_for(snapshot) else {
        return Ok(None);
    };
    let timeout = if snapshot.leaves_files_out {
        CHANGED_FILES_TIMEOUT
    } else {
        ANALYZER_TIMEOUT
    };
    let mut command = polyglot_command(&binary, snapshot, commit_oid);
    let output = run_cancellable(
        &mut command,
        None,
        ProcessLimits::new(timeout).with_max_stdout_bytes(MAX_OUTPUT_BYTES),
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
fn run_analyzer(
    snapshot: &Snapshot,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<AnalyzerOutput> {
    use scope_dependency_analyzer::ANALYZE_COMMAND;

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
