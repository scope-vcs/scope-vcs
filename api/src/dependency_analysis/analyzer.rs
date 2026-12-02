use super::snapshot::Snapshot;
use scope_domain::dependency_analysis::AnalyzerOutput;
use scope_git_process::ProcessCancellation;

#[cfg(not(test))]
pub(super) fn run_analyzer(
    snapshot: &Snapshot,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<AnalyzerOutput> {
    use scope_dependency_analyzer::{ANALYZE_COMMAND, MANIFEST_FLAG, MAX_OUTPUT_BYTES};
    use scope_git_process::{ProcessLimits, run_cancellable};
    use std::{process::Command, time::Duration};

    const ANALYZER_TIMEOUT: Duration = Duration::from_secs(120);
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
pub(super) fn run_analyzer(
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
