use super::{
    fsio::{read_json, write_json},
    store::NativeStore,
};
use anyhow::Context;
use scope_domain::views::{ViewId, ZoneId};
use scope_vcs::{ChangeId, MARKER_FILE};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime},
};

const LOCK_FILE: &str = "workspaces.lock";
const REGISTRY_FILE: &str = "workspaces.json";
const LOCK_ATTEMPTS: u32 = 200;
const STALE_LOCK: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RegisteredWorkspace {
    pub path: PathBuf,
    pub view: ViewId,
    pub change_id: Option<ChangeId>,
    pub frontier: BTreeMap<ZoneId, u64>,
}

impl RegisteredWorkspace {
    pub(crate) fn present(&self) -> bool {
        self.path.join(MARKER_FILE).is_file()
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Registry {
    workspaces: Vec<RegisteredWorkspace>,
}

struct RegistryLock {
    path: PathBuf,
}

impl RegistryLock {
    fn acquire(store: &NativeStore) -> anyhow::Result<Self> {
        let path = store.root().join(LOCK_FILE);
        for _ in 0..LOCK_ATTEMPTS {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Ok(Self { path }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    if lock_is_stale(&path) {
                        fs::remove_file(&path).ok();
                        continue;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(error) => {
                    return Err(error).with_context(|| format!("lock {}", path.display()));
                }
            }
        }
        anyhow::bail!(
            "another Scope command holds {}; retry when it finishes",
            path.display()
        )
    }
}

fn lock_is_stale(path: &Path) -> bool {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age > STALE_LOCK)
}

impl Drop for RegistryLock {
    fn drop(&mut self) {
        fs::remove_file(&self.path).ok();
    }
}

pub(super) fn list(store: &NativeStore) -> anyhow::Result<Vec<RegisteredWorkspace>> {
    Ok(read_json::<Registry>(&store.root().join(REGISTRY_FILE))?
        .unwrap_or_default()
        .workspaces)
}

pub(super) fn record(store: &NativeStore, workspace: RegisteredWorkspace) -> anyhow::Result<()> {
    let _lock = RegistryLock::acquire(store)?;
    let path = store.root().join(REGISTRY_FILE);
    let mut registry = read_json::<Registry>(&path)?.unwrap_or_default();
    registry
        .workspaces
        .retain(|existing| existing.path != workspace.path);
    registry.workspaces.push(workspace);
    registry
        .workspaces
        .sort_by(|left, right| left.path.cmp(&right.path));
    write_json(&path, &registry)
}
