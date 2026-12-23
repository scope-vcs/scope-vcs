use super::{
    checkout::Workspace,
    deps::{DependencyLeak, DependencyLeaks, dependency_leaks, workspace_manifest},
    push::policy_rejection,
    registry::{self, RegisteredWorkspace},
    scan::{ChangeKind, LocalChange, scan},
};
use scope_dependency_analyzer::SnapshotManifest;
use scope_domain::{
    dependency_graph::DependencyGraph,
    policy::ScopePath,
    views::{ViewId, ZoneId},
};
use scope_vcs::{ChangeId, WriteTarget};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize)]
pub(crate) struct StatusReport {
    pub workspace: PathBuf,
    pub repository: String,
    pub view: ViewId,
    pub change_id: Option<ChangeId>,
    pub frontier: BTreeMap<ZoneId, u64>,
    pub clean: bool,
    pub changes: Vec<LocalChange>,
    pub protected_paths: Vec<ScopePath>,
    pub dependency_leaks: Vec<DependencyLeak>,
    pub dependency_leak_count: usize,
    pub dependency_analysis: Option<String>,
    pub scanned_files: usize,
    pub hashed_files: usize,
}

pub(crate) type Analyzer<'a> =
    &'a dyn Fn(&Path, &SnapshotManifest) -> anyhow::Result<DependencyGraph>;

pub(crate) fn workspace_status(
    workspace: &mut Workspace,
    analyze: Analyzer<'_>,
) -> anyhow::Result<StatusReport> {
    let mut scanned = scan(&workspace.root, &workspace.marker.files, &|path| {
        workspace.added_zone(path)
    })?;
    if workspace.marker.request.is_none() {
        for change in scanned.changes.iter_mut().filter(|change| change.protected) {
            change.protected = policy_rejection(workspace, WriteTarget::Main, change).is_some();
        }
    }
    if !scanned.refreshed.is_empty() {
        let mut files = workspace.marker.files.clone();
        for refreshed in &scanned.refreshed {
            if let Some(file) = files.iter_mut().find(|file| file.path == refreshed.path) {
                *file = refreshed.clone();
            }
        }
        workspace.marker.set_files(files);
        workspace.marker.save(&workspace.root, &workspace.store)?;
    }
    let needs_analysis = scanned
        .changes
        .iter()
        .any(|change| change.status != ChangeKind::Deleted);
    let (leaks, dependency_analysis) = if needs_analysis {
        let files = &workspace.marker.files;
        let checked = analyze(
            &workspace.root,
            &workspace_manifest(files, &scanned.changes),
        )
        .and_then(|graph| {
            let leaks = dependency_leaks(&graph, files, &scanned.changes, &workspace.config)?;
            Ok((leaks, analysis_label(&graph)))
        });
        match checked {
            Ok((leaks, label)) => (leaks, Some(label)),
            Err(error) => (
                DependencyLeaks::default(),
                Some(format!("failed: {error:#}")),
            ),
        }
    } else {
        (DependencyLeaks::default(), None)
    };
    Ok(StatusReport {
        workspace: workspace.root.clone(),
        repository: workspace.repository(),
        view: workspace.marker.view.clone(),
        change_id: workspace.marker.change_id,
        frontier: workspace.marker.frontier.clone(),
        clean: scanned.changes.is_empty(),
        protected_paths: scanned
            .changes
            .iter()
            .filter(|change| change.protected)
            .map(|change| change.path.clone())
            .collect(),
        changes: scanned.changes,
        dependency_leaks: leaks.leaks,
        dependency_leak_count: leaks.count,
        dependency_analysis,
        scanned_files: scanned.scanned_files,
        hashed_files: scanned.hashed_files,
    })
}

fn analysis_label(graph: &DependencyGraph) -> String {
    graph.gaps.iter().find(|gap| gap.path == ".").map_or_else(
        || "complete".to_string(),
        |gap| format!("incomplete: {}", gap.reason),
    )
}

#[derive(Debug, Serialize)]
pub(crate) struct ListedWorkspace {
    #[serde(flatten)]
    pub workspace: RegisteredWorkspace,
    pub present: bool,
    pub current: bool,
}

pub(crate) fn list_workspaces(workspace: &Workspace) -> anyhow::Result<Vec<ListedWorkspace>> {
    Ok(registry::list(&workspace.store)?
        .into_iter()
        .map(|registered| ListedWorkspace {
            present: registered.present(),
            current: registered.path == workspace.root,
            workspace: registered,
        })
        .collect())
}

pub(crate) fn status_lines(report: &StatusReport) -> Vec<String> {
    let mut lines = vec![format!(
        "Native workspace {} ({} view) at {}",
        report.repository,
        report.view,
        report.workspace.display()
    )];
    if report.clean {
        lines.push("Clean; nothing to push.".to_string());
    }
    for change in &report.changes {
        let status = match change.status {
            ChangeKind::Added => "added",
            ChangeKind::Modified => "modified",
            ChangeKind::Deleted => "deleted",
        };
        let protected = if change.protected { " [protected]" } else { "" };
        lines.push(format!(
            "  {status:<9} {} [{}]{protected}",
            change.path, change.zone
        ));
    }
    for leak in &report.dependency_leaks {
        lines.push(format!(
            "warning: {} ({}) imports {} ({}), which {} cannot read",
            leak.importer,
            leak.importer_zone,
            leak.target,
            leak.target_zone,
            leak.leaked_views
                .iter()
                .map(ViewId::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let unlisted = report
        .dependency_leak_count
        .saturating_sub(report.dependency_leaks.len());
    if unlisted > 0 {
        lines.push(format!(
            "warning: {unlisted} more imports point at files some readers cannot read"
        ));
    }
    if let Some(analysis) = report
        .dependency_analysis
        .as_deref()
        .filter(|analysis| *analysis != "complete")
    {
        lines.push(format!("warning: dependency analysis {analysis}"));
    }
    lines
}
