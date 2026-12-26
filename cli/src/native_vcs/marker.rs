use super::{
    fsio::{read_json, write_json},
    push::PendingPush,
    registry::{self, RegisteredWorkspace},
    store::NativeStore,
};
use crate::error::CliError;
use scope_domain::{
    policy::ScopePath,
    views::{ViewId, ZoneId},
};
use scope_vcs::{ChangeId, FileMode, MARKER_FILE, ObjectId};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const MARKER_KIND: &str = "scope.native-workspace";
const MARKER_VERSION: u8 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CachedFile {
    #[serde(rename = "p")]
    pub path: ScopePath,
    #[serde(rename = "t")]
    pub mtime_nanos: u64,
    #[serde(rename = "s")]
    pub size_bytes: u64,
    #[serde(rename = "o")]
    pub object_id: ObjectId,
    #[serde(rename = "z")]
    pub zone: ZoneId,
    #[serde(rename = "m")]
    pub mode: FileMode,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WorkspaceMarker {
    pub kind: String,
    pub version: u8,
    pub repo_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incarnation_id: Option<String>,
    pub owner: String,
    pub repo: String,
    pub api_url: String,
    pub view: ViewId,
    pub change_id: Option<ChangeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_digest: Option<String>,
    pub frontier: BTreeMap<ZoneId, u64>,
    pub files: Vec<CachedFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pending_push: Option<PendingPush>,
}

pub(crate) struct WorkspaceIdentity {
    pub repo_id: String,
    pub incarnation_id: Option<String>,
    pub owner: String,
    pub repo: String,
    pub api_url: String,
    pub view: ViewId,
}

impl WorkspaceMarker {
    pub(crate) fn new(identity: WorkspaceIdentity) -> Self {
        Self {
            kind: MARKER_KIND.to_string(),
            version: MARKER_VERSION,
            repo_id: identity.repo_id,
            incarnation_id: identity.incarnation_id,
            owner: identity.owner,
            repo: identity.repo,
            api_url: identity.api_url,
            view: identity.view,
            change_id: None,
            policy_digest: None,
            frontier: BTreeMap::new(),
            files: Vec::new(),
            request: None,
            pending_push: None,
        }
    }

    pub(crate) fn load(root: &Path) -> anyhow::Result<Self> {
        let marker: Self = read_json(&root.join(MARKER_FILE))?.ok_or_else(|| {
            CliError::usage(format!(
                "{} is not a native Scope workspace",
                root.display()
            ))
        })?;
        if marker.kind != MARKER_KIND || marker.version != MARKER_VERSION {
            anyhow::bail!("unsupported native workspace marker in {}", root.display());
        }
        Ok(marker)
    }

    pub(crate) fn require_settled(&self) -> anyhow::Result<()> {
        if self.pending_push.is_some() {
            return Err(CliError::conflict("A push is pending. Run scope workspace push again to recover it. If recovery is unavailable, check repository history before using scope workspace abandon-push --yes.").into());
        }
        Ok(())
    }

    pub(crate) fn abandon_push(&mut self, root: &Path) -> anyhow::Result<()> {
        if self.pending_push.take().is_none() {
            return Err(CliError::usage("No pending push in this workspace").into());
        }
        self.persist(root)
    }

    pub(crate) fn set_files(&mut self, mut files: Vec<CachedFile>) {
        files.sort_by(|left, right| left.path.cmp(&right.path));
        self.files = files;
    }

    pub(super) fn refresh_files(&mut self, refreshed: Vec<CachedFile>) {
        let mut refreshed = refreshed
            .into_iter()
            .map(|file| (file.path.clone(), file))
            .collect::<BTreeMap<_, _>>();
        for file in &mut self.files {
            if let Some(current) = refreshed.remove(&file.path) {
                *file = current;
            }
        }
    }

    pub(super) fn persist(&self, root: &Path) -> anyhow::Result<()> {
        write_json(&root.join(MARKER_FILE), self)?;
        #[cfg(unix)]
        std::fs::File::open(root)?.sync_all()?;
        Ok(())
    }

    pub(crate) fn save(&self, root: &Path, store: &NativeStore) -> anyhow::Result<()> {
        self.persist(root)?;
        registry::record(
            store,
            RegisteredWorkspace {
                path: root.to_path_buf(),
                view: self.view.clone(),
                change_id: self.change_id,
                frontier: self.frontier.clone(),
            },
        )
    }
}

pub(crate) fn workspace_marker(start: &Path) -> Option<WorkspaceMarker> {
    WorkspaceMarker::load(&find_workspace_root(start).ok()?).ok()
}

pub(crate) fn workspace_root(start: &Path) -> Option<PathBuf> {
    find_workspace_root(start).ok()
}

pub(super) fn find_workspace_root(start: &Path) -> anyhow::Result<PathBuf> {
    let mut current = Some(start);
    while let Some(dir) = current {
        if dir.join(MARKER_FILE).is_file() {
            return Ok(dir.to_path_buf());
        }
        current = dir.parent();
    }
    Err(CliError::usage(format!(
        "{} is not inside a native Scope workspace; run scope clone --native first",
        start.display()
    ))
    .into())
}
