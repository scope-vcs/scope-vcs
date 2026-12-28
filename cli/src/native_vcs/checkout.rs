use super::{
    client::NativeRemote,
    fetch::{FetchStats, Synced, ViewContext, head_open_request, missing, needs_open, snapshot},
    fsio::ensure_empty_dir,
    marker::{AppliedFiles, WorkspaceIdentity, WorkspaceMarker, find_workspace_root},
    materialize::materialize,
    paths::absolute,
    store::NativeStore,
};
use crate::error::CliError;
use scope_domain::{
    policy::ScopePath,
    repo_config::RepoConfig,
    views::{ViewId, Views, ZoneId},
};
use scope_vcs::{ChangeId, WriteTarget};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize)]
pub(crate) struct CheckoutReport {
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

pub(crate) struct CloneTarget<'a> {
    pub owner: &'a str,
    pub repo: &'a str,
    pub api_url: &'a str,
    pub view: &'a ViewId,
    pub config: &'a RepoConfig,
    pub labels_authoritative: bool,
    pub destination: &'a Path,
}

pub(crate) struct Workspace {
    _marker_lock: std::fs::File,
    pub root: PathBuf,
    pub marker: WorkspaceMarker,
    pub store: NativeStore,
    pub config: RepoConfig,
    pub labels_authoritative: bool,
}

impl Workspace {
    pub(crate) fn discover(start: &Path, store_base: &Path) -> anyhow::Result<Self> {
        let start = absolute(start)?;
        let root = find_workspace_root(&start.canonicalize().unwrap_or(start))?;
        let locks = store_base.join("workspace-locks");
        std::fs::create_dir_all(&locks)?;
        let key = blake3::hash(root.as_os_str().as_encoded_bytes());
        let marker_lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(locks.join(key.to_hex().as_str()))?;
        marker_lock.try_lock().map_err(|error| {
            CliError::conflict(format!("cannot lock workspace {}: {error}", root.display()))
        })?;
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
            _marker_lock: marker_lock,
            root,
            marker,
            store,
            config,
            labels_authoritative,
        })
    }

    pub(crate) fn added_zone(&self, path: &ScopePath) -> ZoneId {
        if self.labels_authoritative {
            return self.config.label_for_path(path);
        }
        let visible = self.config.views().view_zones(&self.marker.view);
        match (visible.len(), visible.into_iter().next()) {
            (1, Some(zone)) => zone,
            _ => self.config.label_for_path(path),
        }
    }

    pub(crate) fn main_target(&self) -> WriteTarget {
        if self.marker.frontier.values().all(|head| *head == 0) {
            WriteTarget::FirstMain
        } else {
            WriteTarget::Main
        }
    }

    pub(crate) fn repository(&self) -> String {
        format!("{}/{}", self.marker.owner, self.marker.repo)
    }
}

fn normalize_lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                normalized.push(component.as_os_str());
            }
        }
    }
    normalized
}

fn reject_nested_destination(destination: &Path) -> anyhow::Result<()> {
    let mut current = normalize_lexical(destination);
    let mut descended = false;
    while !current.exists() {
        let Some(parent) = current.parent() else {
            break;
        };
        current = parent.to_path_buf();
        descended = true;
    }
    let resolved = current.canonicalize().unwrap_or(current);
    let ancestors = resolved.ancestors().skip(usize::from(!descended));
    for ancestor in ancestors {
        if ancestor.join(scope_vcs::MARKER_FILE).exists() {
            return Err(CliError::usage(format!(
                "cannot create a native workspace inside existing workspace {}",
                ancestor.display()
            ))
            .into());
        }
    }
    Ok(())
}

fn prepare_destination(destination: &Path) -> anyhow::Result<PathBuf> {
    let destination = absolute(destination)?;
    reject_nested_destination(&destination)?;
    ensure_empty_dir(&destination)?;
    let canonical = destination.canonicalize()?;
    reject_nested_destination(&canonical)?;
    Ok(canonical)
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

pub(crate) fn clone_native(
    remote: &NativeRemote<'_>,
    store_base: &Path,
    target: CloneTarget<'_>,
) -> anyhow::Result<CheckoutReport> {
    require_view(target.config, target.view)?;
    let destination = prepare_destination(target.destination)?;
    let response = remote.open(target.view, &head_open_request())?;
    let store = NativeStore::open(
        store_base,
        target.api_url,
        &response.repo_id,
        response.incarnation_id.as_deref(),
    )?;
    let context = ViewContext {
        remote,
        store: &store,
        views: target.config.views(),
        view: target.view,
    };
    let mut stats = FetchStats::default();
    context.install_open(&response)?;
    store.install_repo_config(target.config, target.labels_authoritative)?;
    context.fetch_slabs(&response.published_slabs, &mut stats)?;
    let marker = WorkspaceMarker::new(WorkspaceIdentity {
        repo_id: response.repo_id.clone(),
        incarnation_id: response.incarnation_id.clone(),
        owner: target.owner.to_string(),
        repo: target.repo.to_string(),
        api_url: target.api_url.to_string(),
        view: target.view.clone(),
    });
    let local = Local {
        store: &store,
        views: target.config.views(),
        destination: &destination,
    };
    populate(
        &local,
        Some(&context),
        marker,
        Some(Synced::opened(response)),
        stats,
    )
}

pub(crate) fn add_is_cached(source: &Workspace, view: &ViewId) -> anyhow::Result<bool> {
    require_view(&source.config, view)?;
    let views = source.config.views();
    if needs_open(&source.store, views, view)? {
        return Ok(false);
    }
    let (_, entries) = snapshot(&source.store, views, view)?;
    Ok(missing(&source.store, &entries).is_empty())
}

pub(crate) fn add_workspace(
    remote: Option<&NativeRemote<'_>>,
    source: &Workspace,
    destination: &Path,
    view: &ViewId,
) -> anyhow::Result<CheckoutReport> {
    require_view(&source.config, view)?;
    let destination = prepare_destination(destination)?;
    let mut stats = FetchStats::default();
    let context = remote.map(|remote| ViewContext {
        remote,
        store: &source.store,
        views: source.config.views(),
        view,
    });
    let marker = WorkspaceMarker {
        view: view.clone(),
        version: super::marker::MARKER_VERSION,
        change_id: None,
        files: Vec::new(),
        request: None,
        request_heads: BTreeMap::new(),
        pending_push: None,
        applying: AppliedFiles::new(),
        ..source.marker.clone()
    };
    let opened = match &context {
        Some(context) if context.needs_open()? => Some(context.open(&mut stats, None)?),
        _ => None,
    };
    let local = Local {
        store: &source.store,
        views: source.config.views(),
        destination: &destination,
    };
    populate(&local, context.as_ref(), marker, opened, stats)
}

struct Local<'a> {
    store: &'a NativeStore,
    views: &'a Views,
    destination: &'a Path,
}

fn populate(
    local: &Local<'_>,
    fetch: Option<&ViewContext<'_>>,
    mut marker: WorkspaceMarker,
    opened: Option<Synced>,
    mut stats: FetchStats,
) -> anyhow::Result<CheckoutReport> {
    let Local {
        store,
        views,
        destination,
    } = *local;
    let (frontier, entries) = snapshot(store, views, &marker.view)?;
    if let Some(opened) = opened {
        if opened.frontier != frontier {
            anyhow::bail!("the shared cache advanced during checkout; retry");
        }
        opened.set_marker(&mut marker);
    } else {
        let (change_id, policy) = store.provenance_for_frontier(&frontier)?;
        if policy.is_some()
            || frontier
                .iter()
                .any(|(zone, head)| marker.frontier.get(zone) != Some(head))
        {
            marker.policy_digest = policy;
        }
        marker.change_id = change_id;
        marker.frontier = frontier;
    }
    if let Some(context) = fetch {
        context.ensure_objects(&entries, &mut stats)?;
    }
    let report = materialize(destination, store, &[], &entries)?;
    marker.set_files(report.files);
    marker.save(destination, store)?;
    Ok(CheckoutReport {
        repository: format!("{}/{}", marker.owner, marker.repo),
        directory: destination.to_path_buf(),
        view: marker.view.clone(),
        repo_id: marker.repo_id.clone(),
        store: store.root().to_path_buf(),
        change_id: marker.change_id,
        frontier: marker.frontier.clone(),
        files: marker.files.len(),
        objects_stored: stats.objects_stored,
        slabs_fetched: stats.slabs_fetched,
        round_trips: fetch.map_or(0, |context| context.remote.round_trips()),
    })
}
