use super::{
    checkout::Workspace,
    client::NativeRemote,
    fetch::{FetchStats, ViewContext},
    materialize::materialize,
};
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_vcs::ChangeId;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Serialize)]
pub struct SyncReport {
    pub change_id: Option<ChangeId>,
    pub frontier: BTreeMap<ZoneId, u64>,
    pub written: Vec<ScopePath>,
    pub removed: Vec<ScopePath>,
    pub unchanged: usize,
    pub objects_received: usize,
    pub objects_stored: usize,
    pub slabs_fetched: usize,
    pub round_trips: usize,
}

pub fn sync_workspace(
    remote: &NativeRemote<'_>,
    workspace: &mut Workspace,
) -> anyhow::Result<SyncReport> {
    let view = workspace.marker.view.clone();
    let context = ViewContext {
        remote,
        store: &workspace.store,
        views: workspace.config.views(),
        view: &view,
    };
    let mut stats = FetchStats::default();
    let change_id = if context.needs_open()? {
        context.open(false, &mut stats)?.change_id
    } else {
        context.sync(&mut stats)?
    };
    let entries = context.visible_entries()?;
    context.ensure_objects(&entries, &mut stats)?;
    let report = materialize(
        &workspace.root,
        &workspace.store,
        &workspace.marker.files,
        &entries,
    )?;
    let frontier = workspace.store.frontier(workspace.config.views(), &view)?;
    workspace.marker.change_id = change_id;
    workspace.marker.frontier = frontier.clone();
    workspace.marker.set_files(report.files);
    workspace.marker.save(&workspace.root, &workspace.store)?;
    Ok(SyncReport {
        change_id,
        frontier,
        written: report.written,
        removed: report.removed,
        unchanged: report.unchanged,
        objects_received: stats.objects_received,
        objects_stored: stats.objects_stored,
        slabs_fetched: stats.slabs_fetched,
        round_trips: remote.round_trips(),
    })
}
