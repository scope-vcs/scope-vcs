mod cache;
mod snapshot;

use crate::{
    git_repo::GitRepo,
    progress::{CancellationToken, run_cancellable},
};
use anyhow::{Context, bail};
use scope_dependency_analyzer::{
    ANALYZE_COMMAND, MANIFEST_FLAG, MAX_OUTPUT_BYTES, SNAPSHOT_MANIFEST_FILE, SnapshotManifest,
    write_snapshot_manifest,
};
use scope_domain::{
    dependency_analysis::{
        DependencyGap, ExtractorVersions, JS_TS_EXTRACTOR, POLYGLOT_FAILURE_GAP,
    },
    dependency_graph::DependencyGraph,
};
use std::{
    path::Path,
    process::Command,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread::{self, JoinHandle},
    time::Duration,
};

const ANALYZER_TIMEOUT: Duration = Duration::from_secs(120);
const WORKSPACE_REVISION: &str = "workspace";

pub(crate) struct AnalysisJob {
    receiver: Receiver<Result<DependencyGraph, String>>,
    cancellation: CancellationToken,
    worker: Option<JoinHandle<()>>,
    completed: bool,
}

impl AnalysisJob {
    pub(crate) fn start(repo: &GitRepo, reviewed_head_oid: &str) -> Self {
        let (sender, receiver) = mpsc::channel();
        let cancellation = CancellationToken::new();
        let worker_cancellation = cancellation.clone();
        let root = repo.root.clone();
        let commit = reviewed_head_oid.to_owned();
        let worker = thread::spawn(move || {
            let result = analyze_cached(&root, &commit, &worker_cancellation, analyze_snapshot)
                .map_err(|error| format!("{error:#}"));
            sender.send(result).ok();
        });
        Self {
            receiver,
            cancellation,
            worker: Some(worker),
            completed: false,
        }
    }

    pub(crate) fn try_result(&mut self) -> Option<Result<DependencyGraph, String>> {
        if self.completed {
            return None;
        }
        match self.receiver.try_recv() {
            Ok(result) => {
                self.completed = true;
                Some(result)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.completed = true;
                Some(Err("Dependency analysis stopped before completing".into()))
            }
        }
    }
}

impl Drop for AnalysisJob {
    fn drop(&mut self) {
        self.cancellation.cancel();
        if let Some(worker) = self.worker.take() {
            worker.join().ok();
        }
    }
}

fn analyze_cached(
    repo: &Path,
    commit: &str,
    cancellation: &CancellationToken,
    analyze: impl FnOnce(&Path, &Path, &str, &CancellationToken) -> anyhow::Result<DependencyGraph>,
) -> anyhow::Result<DependencyGraph> {
    snapshot::validate_commit(commit)?;
    cancellation.check()?;
    let cache_path = cache::path(repo, commit, cancellation).ok();
    if let Some(analysis) = cache_path
        .as_deref()
        .and_then(|path| cache::read(path, commit))
    {
        return Ok(analysis);
    }
    let snapshot = snapshot::materialize(repo, commit, cancellation)?;
    cancellation.check()?;
    let analysis = analyze(
        snapshot.path(),
        snapshot.manifest_path(),
        commit,
        cancellation,
    )?;
    cancellation.check()?;
    if let Some(path) = cache_path
        && analysis.extractor_versions == ExtractorVersions::polyglot_default()
    {
        cache::write(&path, &analysis).ok();
    }
    Ok(analysis)
}

fn analyze_snapshot(
    snapshot: &Path,
    manifest: &Path,
    commit: &str,
    cancellation: &CancellationToken,
) -> anyhow::Result<DependencyGraph> {
    let executable = std::env::current_exe().context("Find the running Scope executable")?;
    let source = AnalysisSource {
        snapshot,
        manifest: Some(manifest),
        commit,
    };
    analyze_source(&executable, source, cancellation)
}

pub(crate) fn analyze_workspace(
    root: &Path,
    manifest: &SnapshotManifest,
    cancellation: &CancellationToken,
) -> anyhow::Result<DependencyGraph> {
    let directory = tempfile::Builder::new()
        .prefix("scope-dependency-")
        .tempdir()?;
    let manifest_path = directory.path().join(SNAPSHOT_MANIFEST_FILE);
    write_snapshot_manifest(&manifest_path, manifest)?;
    analyze_snapshot(root, &manifest_path, WORKSPACE_REVISION, cancellation)
}

pub fn analyze_snapshot_with(
    executable: &Path,
    snapshot: &Path,
    commit: &str,
    cancellation: &CancellationToken,
) -> anyhow::Result<DependencyGraph> {
    let source = AnalysisSource {
        snapshot,
        manifest: None,
        commit,
    };
    analyze_source(executable, source, cancellation)
}

#[derive(Clone, Copy)]
struct AnalysisSource<'a> {
    snapshot: &'a Path,
    manifest: Option<&'a Path>,
    commit: &'a str,
}

fn analyze_source(
    executable: &Path,
    source: AnalysisSource<'_>,
    cancellation: &CancellationToken,
) -> anyhow::Result<DependencyGraph> {
    let error = match run_analyzer(executable, source, None, cancellation) {
        Ok(graph) => return Ok(graph),
        Err(error) => error,
    };
    cancellation.check()?;
    let Ok(mut graph) = run_analyzer(executable, source, Some(JS_TS_EXTRACTOR), cancellation)
    else {
        cancellation.check()?;
        return Err(error);
    };
    graph.gaps.push(DependencyGap {
        path: ".".into(),
        reason: POLYGLOT_FAILURE_GAP.into(),
    });
    Ok(graph)
}

fn run_analyzer(
    executable: &Path,
    source: AnalysisSource<'_>,
    languages: Option<&str>,
    cancellation: &CancellationToken,
) -> anyhow::Result<DependencyGraph> {
    let mut command = Command::new(executable);
    command.env_clear();
    for key in ["SystemRoot", "WINDIR", "TEMP", "TMP", "TMPDIR"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command
        .current_dir(source.snapshot)
        .arg(ANALYZE_COMMAND)
        .arg(source.snapshot)
        .args(["--format", "graph", "--commit", source.commit]);
    if let Some(manifest) = source.manifest {
        command.arg(MANIFEST_FLAG).arg(manifest);
    }
    if let Some(languages) = languages {
        command.args(["--languages", languages]);
    }
    let output = run_cancellable(
        &mut command,
        None,
        cancellation,
        ANALYZER_TIMEOUT,
        MAX_OUTPUT_BYTES,
    )
    .context("Check imports")?;
    if !output.status.success() {
        bail!(
            "Dependency analyzer failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    DependencyGraph::from_bytes(&output.stdout).context("Read dependency analysis result")
}
