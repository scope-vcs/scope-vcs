use super::{
    checkout::Workspace,
    deps::{DependencyLeak, dependency_leaks},
    push::policy_rejection,
    registry::{self, RegisteredWorkspace},
    scan::{ChangeKind, LocalChange, scan},
};
use scope_domain::{
    dependency_analysis::AnalyzerOutput,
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
    pub dependency_analysis: Option<String>,
    pub scanned_files: usize,
    pub hashed_files: usize,
}

pub(crate) type Analyzer<'a> = &'a dyn Fn(&Path) -> anyhow::Result<AnalyzerOutput>;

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
    let (dependency_leaks, dependency_analysis) = if needs_analysis {
        match analyze(&workspace.root) {
            Ok(output) => (
                dependency_leaks(
                    &output,
                    &workspace.marker.files,
                    &scanned.changes,
                    &workspace.config,
                ),
                Some("complete".to_string()),
            ),
            Err(error) => (Vec::new(), Some(format!("failed: {error:#}"))),
        }
    } else {
        (Vec::new(), None)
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
        dependency_leaks,
        dependency_analysis,
        scanned_files: scanned.scanned_files,
        hashed_files: scanned.hashed_files,
    })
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
    if let Some(analysis) = report
        .dependency_analysis
        .as_deref()
        .filter(|analysis| analysis.starts_with("failed"))
    {
        lines.push(format!("warning: dependency analysis {analysis}"));
    }
    lines
}
