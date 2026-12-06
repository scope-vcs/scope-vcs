use super::{
    client::NativeRemote,
    fetch::{FetchStats, ViewContext},
    fsio::ensure_empty_dir,
    marker::{WorkspaceIdentity, WorkspaceMarker, find_workspace_root},
    materialize::materialize,
    paths::absolute,
    store::NativeStore,
};
use crate::error::CliError;
use scope_domain::{
    policy::ScopePath,
    repo_config::RepoConfig,
    views::{ViewId, ZoneId},
};
use scope_vcs::{ChangeId, MAIN_REF, OpenRequest};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize)]
pub struct CheckoutReport {
    pub repository: String,
    pub directory: PathBuf,
    pub view: ViewId,
    pub repo_id: String,
    pub store: PathBuf,
    pub change_id: Option<ChangeId>,
    pub frontier: BTreeMap<scope_domain::views::ZoneId, u64>,
    pub files: usize,
    pub objects_stored: usize,
    pub slabs_fetched: usize,
    pub round_trips: usize,
}

pub struct CloneTarget<'a> {
    pub owner: &'a str,
    pub repo: &'a str,
    pub api_url: &'a str,
    pub view: &'a ViewId,
    pub config: &'a RepoConfig,
    pub labels_authoritative: bool,
    pub destination: &'a Path,
}

pub struct Workspace {
    pub root: PathBuf,
    pub marker: WorkspaceMarker,
    pub store: NativeStore,
    pub config: RepoConfig,
    pub labels_authoritative: bool,
}

impl Workspace {
    pub fn discover(start: &Path, store_base: &Path) -> anyhow::Result<Self> {
        let start = absolute(start)?;
        let root = find_workspace_root(&start.canonicalize().unwrap_or(start))?;
        let marker = WorkspaceMarker::load(&root)?;
        let store = NativeStore::open(
            store_base,
            &marker.api_url,
            &marker.repo_id,
            marker.incarnation_id.as_deref(),
        )?;
        let config = store.require_repo_config()?;
        let labels_authoritative = store.labels_authoritative()?;
        Ok(Self {
            root,
            marker,
            store,
            config,
            labels_authoritative,
        })
    }

    pub fn added_zone(&self, path: &ScopePath) -> ZoneId {
        if self.labels_authoritative {
            return self.config.label_for_path(path);
        }
        let visible = self.config.views().view_zones(&self.marker.view);
        match (visible.len(), visible.into_iter().next()) {
            (1, Some(zone)) => zone,
            _ => self.config.label_for_path(path),
        }
    }

    pub fn repository(&self) -> String {
        format!("{}/{}", self.marker.owner, self.marker.repo)
    }
}

fn prepare_destination(destination: &Path) -> anyhow::Result<PathBuf> {
    let destination = absolute(destination)?;
    ensure_empty_dir(&destination)?;
    Ok(destination.canonicalize()?)
}

fn require_view(config: &RepoConfig, view: &ViewId) -> anyhow::Result<()> {
    if config.views().get(view).is_some() {
        return Ok(());
    }
    Err(CliError::usage(format!(
        "Unknown repository view {view}; choose one of {}",
        config
            .views()
            .iter()
            .map(|definition| definition.id.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    ))
    .into())
}

pub fn clone_native(
    remote: &NativeRemote<'_>,
    store_base: &Path,
    target: CloneTarget<'_>,
) -> anyhow::Result<CheckoutReport> {
    require_view(target.config, target.view)?;
    let destination = prepare_destination(target.destination)?;
    let response = remote.open(
        target.view,
        &OpenRequest {
            ref_name: MAIN_REF.to_string(),
            include_history: true,
        },
    )?;
    let store = NativeStore::open(
        store_base,
        target.api_url,
        &response.repo_id,
        response.incarnation_id.as_deref(),
    )?;
    store.install_repo_config(target.config, target.labels_authoritative)?;
    let context = ViewContext {
        remote,
        store: &store,
        views: target.config.views(),
        view: target.view,
    };
    let mut stats = FetchStats::default();
    context.install_open(&response)?;
    context.fetch_slabs(&response.published_slabs, &mut stats)?;
    let marker = WorkspaceMarker::new(WorkspaceIdentity {
        repo_id: response.repo_id.clone(),
        incarnation_id: response.incarnation_id.clone(),
        owner: target.owner.to_string(),
        repo: target.repo.to_string(),
        api_url: target.api_url.to_string(),
        view: target.view.clone(),
    });
    populate(&context, &destination, marker, response.change_id, stats)
}

pub fn add_workspace(
    remote: &NativeRemote<'_>,
    source: &Workspace,
    destination: &Path,
    view: &ViewId,
) -> anyhow::Result<CheckoutReport> {
    require_view(&source.config, view)?;
    let destination = prepare_destination(destination)?;
    let context = ViewContext {
        remote,
        store: &source.store,
        views: source.config.views(),
        view,
    };
    let mut stats = FetchStats::default();
    let change_id = if context.needs_open()? {
        context.open(false, &mut stats)?.change_id
    } else {
        source.marker.change_id
    };
    let marker = WorkspaceMarker {
        view: view.clone(),
        change_id: None,
        frontier: BTreeMap::new(),
        files: Vec::new(),
        ..source.marker.clone()
    };
    populate(&context, &destination, marker, change_id, stats)
}

fn populate(
    context: &ViewContext<'_>,
    destination: &Path,
    mut marker: WorkspaceMarker,
    change_id: Option<ChangeId>,
    mut stats: FetchStats,
) -> anyhow::Result<CheckoutReport> {
    let (frontier, entries) = context.snapshot()?;
    context.ensure_objects(&entries, &mut stats)?;
    let report = materialize(destination, context.store, &[], &entries)?;
    marker.change_id = change_id;
    marker.frontier = frontier;
    marker.set_files(report.files);
    marker.save(destination, context.store)?;
    Ok(CheckoutReport {
        repository: format!("{}/{}", marker.owner, marker.repo),
        directory: destination.to_path_buf(),
        view: marker.view.clone(),
        repo_id: marker.repo_id.clone(),
        store: context.store.root().to_path_buf(),
        change_id,
        frontier: marker.frontier.clone(),
        files: marker.files.len(),
        objects_stored: stats.objects_stored,
        slabs_fetched: stats.slabs_fetched,
        round_trips: context.remote.round_trips(),
    })
}
