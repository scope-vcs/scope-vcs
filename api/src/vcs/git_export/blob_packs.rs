use super::{BARE_REPO, Blobs, GIT_EXPORT_DIR, MAX_EXPORT_BYTES, fast_import, private_temp_dir};
use crate::{
    error::ApiError,
    git::{
        command::{git_command_output_with_timeout, init_bare},
        fetch_timing::{self, Phase},
        run_blocking,
    },
    state::AppState,
    vcs::{access::NativeRepo, storage},
};
use scope_vcs::ObjectId;
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    process::Command,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;
use tracing::Instrument as _;

const MAX_PACKS: usize = 16;
const MAX_CONCURRENT_FILLS: usize = 8;
const IDLE: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Scope {
    repo_id: String,
    view: String,
    incarnation_id: String,
    policy_digest: String,
    request_id: Option<String>,
}

impl Scope {
    fn superseded_by(&self, other: &Self) -> bool {
        (&self.repo_id, &self.view) == (&other.repo_id, &other.view)
            && (&self.incarnation_id, &self.policy_digest)
                != (&other.incarnation_id, &other.policy_digest)
    }
}

#[derive(Default)]
pub(super) struct Packs {
    dir: Option<tempfile::TempDir>,
    oids: BTreeMap<ObjectId, String>,
    count: usize,
    bytes: u64,
}

impl Packs {
    fn holds<'a>(&self, wanted: impl IntoIterator<Item = &'a ObjectId>) -> bool {
        wanted.into_iter().all(|id| self.oids.contains_key(id))
    }

    pub(super) fn oids(&self) -> &BTreeMap<ObjectId, String> {
        &self.oids
    }

    pub(super) fn link_into(&self, repo: &Path) -> Result<(), ApiError> {
        let Some(dir) = &self.dir else {
            return Ok(());
        };
        let target = pack_dir(repo);
        for file in
            std::fs::read_dir(pack_dir(&dir.path().join(BARE_REPO))).map_err(ApiError::internal)?
        {
            let file = file.map_err(ApiError::internal)?;
            match std::fs::hard_link(file.path(), target.join(file.file_name())) {
                Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
                    return Err(ApiError::internal(error));
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn extended(
        &self,
        root: &Path,
        blobs: Blobs,
        wanted: &BTreeMap<ObjectId, u64>,
        timeout: Duration,
    ) -> Result<Self, ApiError> {
        let dir = private_temp_dir(root)?;
        let repo = dir.path().join(BARE_REPO);
        init_bare(&repo, timeout)?;
        self.link_into(&repo)?;
        let mut oids = self.oids.clone();
        oids.extend(fast_import::import_blobs(&repo, blobs, timeout)?);
        let packs = Self::of(dir, oids)?;
        let split = self.count == 0 && packs.count > 1;
        if !split && packs.count <= MAX_PACKS {
            return Ok(packs);
        }
        Ok(packs
            .combined(root, wanted, timeout)
            .unwrap_or_else(|error| {
                tracing::warn!(
                    error = error.operator_diagnostic(),
                    packs = packs.count,
                    "keeping separate Git blob packs that could not be combined"
                );
                packs
            }))
    }

    fn combined(
        &self,
        root: &Path,
        wanted: &BTreeMap<ObjectId, u64>,
        timeout: Duration,
    ) -> Result<Self, ApiError> {
        let Some(source) = &self.dir else {
            return Ok(Self::default());
        };
        let dir = private_temp_dir(root)?;
        let repo = dir.path().join(BARE_REPO);
        init_bare(&repo, timeout)?;
        let mut oids = self.oids.clone();
        oids.retain(|id, _| wanted.contains_key(id));
        let input = oids.values().map(|oid| format!("{oid}\n"));
        git_command_output_with_timeout(
            Command::new("git")
                .arg("--git-dir")
                .arg(source.path().join(BARE_REPO))
                .args([
                    "pack-objects",
                    "--quiet",
                    "--threads=4",
                    "--window-memory=64m",
                ])
                .arg(pack_dir(&repo).join("pack")),
            Some(input.collect::<String>().into_bytes()),
            timeout,
        )?;
        Self::of(dir, oids)
    }

    fn of(dir: tempfile::TempDir, oids: BTreeMap<ObjectId, String>) -> Result<Self, ApiError> {
        let files =
            std::fs::read_dir(pack_dir(&dir.path().join(BARE_REPO))).map_err(ApiError::internal)?;
        let (mut count, mut bytes) = (0, 0);
        for file in files {
            let file = file.map_err(ApiError::internal)?;
            bytes += file.metadata().map_err(ApiError::internal)?.len();
            count += usize::from(file.path().extension().is_some_and(|kind| kind == "pack"));
        }
        Ok(Self {
            dir: Some(dir),
            oids,
            count,
            bytes,
        })
    }
}

fn pack_dir(repo: &Path) -> std::path::PathBuf {
    repo.join("objects").join("pack")
}

struct Entry {
    packs: Arc<Packs>,
    fill: Arc<tokio::sync::Mutex<()>>,
    used: Instant,
}

#[derive(Default)]
struct Entries {
    scopes: HashMap<Scope, Entry>,
    sweeping: bool,
}

pub(crate) struct BlobPacks {
    max_bytes: u64,
    fills: Semaphore,
    entries: Mutex<Entries>,
}

impl BlobPacks {
    pub(crate) fn new(max_bytes: u64) -> Self {
        Self {
            max_bytes,
            fills: Semaphore::new(MAX_CONCURRENT_FILLS),
            entries: Mutex::default(),
        }
    }

    fn entries(&self) -> MutexGuard<'_, Entries> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn open(self: &Arc<Self>, scope: &Scope) -> (Arc<Packs>, Arc<tokio::sync::Mutex<()>>) {
        let mut entries = self.entries();
        let entry = entries
            .scopes
            .entry(scope.clone())
            .or_insert_with(|| Entry {
                packs: Arc::default(),
                fill: Arc::default(),
                used: Instant::now(),
            });
        entry.used = Instant::now();
        let opened = (entry.packs.clone(), entry.fill.clone());
        if !std::mem::replace(&mut entries.sweeping, true) {
            tokio::spawn(sweep(Arc::downgrade(self)));
        }
        opened
    }

    fn publish(&self, scope: &Scope, packs: &Arc<Packs>) {
        let mut dropped = Vec::new();
        let mut entries = self.entries();
        if let Some(entry) = entries.scopes.get_mut(scope) {
            dropped.push(std::mem::replace(&mut entry.packs, packs.clone()));
        }
        let superseded = |found: &Scope, _: &mut Entry| found.superseded_by(scope);
        dropped.extend(
            entries
                .scopes
                .extract_if(superseded)
                .map(|(_, entry)| entry.packs),
        );
        let mut bytes = entries
            .scopes
            .values()
            .map(|entry| entry.packs.bytes)
            .sum::<u64>();
        while bytes > self.max_bytes {
            let oldest = entries
                .scopes
                .iter()
                .filter(|(_, entry)| entry.packs.bytes > 0)
                .min_by_key(|(_, entry)| entry.used)
                .map(|(scope, _)| scope.clone());
            let Some(entry) = oldest.and_then(|scope| entries.scopes.remove(&scope)) else {
                break;
            };
            bytes = bytes.saturating_sub(entry.packs.bytes);
            dropped.push(entry.packs);
        }
        drop(entries);
    }

    fn expire(&self, idle: Duration) -> bool {
        let mut entries = self.entries();
        let stale = |_: &Scope, entry: &mut Entry| entry.used.elapsed() >= idle;
        let dropped = entries.scopes.extract_if(stale).collect::<Vec<_>>();
        entries.sweeping = !entries.scopes.is_empty();
        let sweeping = entries.sweeping;
        drop(entries);
        drop(dropped);
        sweeping
    }
}

async fn sweep(packs: Weak<BlobPacks>) {
    loop {
        tokio::time::sleep(IDLE / 3).await;
        if !packs.upgrade().is_some_and(|packs| packs.expire(IDLE)) {
            return;
        }
    }
}

pub(super) async fn packed(
    state: &AppState,
    repo: &NativeRepo,
    request_id: Option<&str>,
    wanted: BTreeMap<ObjectId, u64>,
) -> Result<Arc<Packs>, ApiError> {
    if wanted.is_empty() {
        return Ok(Arc::default());
    }
    let published_only = request_id.is_none();
    if state.blob_packs.max_bytes == 0 {
        return filled(state, repo, Arc::default(), (wanted, published_only)).await;
    }
    let scope = Scope {
        repo_id: repo.repo_id.clone(),
        view: repo.view.as_str().to_string(),
        incarnation_id: repo.incarnation_id.clone(),
        policy_digest: repo.policy_digest.clone(),
        request_id: request_id.map(str::to_string),
    };
    let (packs, fill) = state.blob_packs.open(&scope);
    if packs.holds(wanted.keys()) {
        return Ok(packs);
    }
    let (state, repo) = (state.clone(), repo.clone());
    let filling = async move {
        let _filling = fill.lock().await;
        let _slot = state
            .blob_packs
            .fills
            .acquire()
            .await
            .map_err(ApiError::internal)?;
        let (packs, _) = state.blob_packs.open(&scope);
        if packs.holds(wanted.keys()) {
            return Ok(packs);
        }
        let packs = filled(&state, &repo, packs, (wanted, published_only)).await?;
        state.blob_packs.publish(&scope, &packs);
        Ok(packs)
    };
    tokio::spawn(fetch_timing::inherit(filling).in_current_span())
        .await
        .map_err(|error| ApiError::internal_message(format!("packing Git blobs failed: {error}")))?
}

async fn filled(
    state: &AppState,
    repo: &NativeRepo,
    packs: Arc<Packs>,
    (wanted, published_only): (BTreeMap<ObjectId, u64>, bool),
) -> Result<Arc<Packs>, ApiError> {
    let missing = wanted
        .keys()
        .filter(|id| !packs.oids.contains_key(*id))
        .copied()
        .collect::<Vec<_>>();
    fetch_timing::path("full");
    let blobs =
        storage::load_objects(state, repo, &missing, MAX_EXPORT_BYTES, published_only).await?;
    if let Some(lost) = missing.iter().find(|id| !blobs.contains_key(id)) {
        return Err(ApiError::internal_message(format!(
            "native object {lost} is missing from storage"
        )));
    }
    let root = state.data_dir.join(GIT_EXPORT_DIR);
    let timeout = state.runtime_budgets.git_command_timeout();
    fetch_timing::phase(Phase::Materialize);
    let packs =
        run_blocking(move || packs.extended(&root, blobs, &wanted, timeout).map(Arc::new)).await?;
    fetch_timing::phase(Phase::Metadata);
    Ok(packs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(view: &str, digest: &str) -> Scope {
        Scope {
            repo_id: "repo".into(),
            view: view.into(),
            incarnation_id: "inc".into(),
            policy_digest: digest.into(),
            request_id: None,
        }
    }

    fn sized(bytes: u64) -> Arc<Packs> {
        Arc::new(Packs {
            bytes,
            ..Packs::default()
        })
    }

    #[tokio::test]
    async fn packs_leave_disk_when_superseded_over_budget_or_idle() {
        let cache = Arc::new(BlobPacks::new(100));
        let held = |scope: &Scope| {
            let entries = cache.entries();
            entries.scopes.get(scope).map(|entry| entry.packs.bytes)
        };
        let publish = |scope: &Scope, bytes| {
            cache.open(scope);
            cache.publish(scope, &sized(bytes));
        };
        let (old, public) = (scope("private", "old"), scope("public", "old"));
        publish(&old, 40);
        publish(&public, 40);
        let new = scope("private", "new");
        publish(&new, 40);
        assert_eq!((held(&old), held(&public)), (None, Some(40)));
        cache.open(&public);
        publish(&scope("internal", "new"), 40);
        assert_eq!((held(&new), held(&public)), (None, Some(40)));
        assert!(!cache.expire(Duration::ZERO));
        assert_eq!(held(&public), None);
    }

    #[test]
    fn many_small_updates_repack_into_only_the_wanted_contents() {
        let root = tempfile::tempdir().unwrap();
        let timeout = Duration::from_secs(30);
        let mut packs = Packs::default();
        let mut history = Vec::new();
        for round in 0..=MAX_PACKS {
            let bytes = format!("round {round}\n").into_bytes();
            let id = scope_vcs::blob_id(&bytes);
            history.push((id, bytes.clone()));
            let wanted = history.iter().rev().take(3);
            let wanted = wanted
                .map(|(id, bytes)| (*id, bytes.len() as u64))
                .collect();
            let blobs = Blobs::from([(id, bytes)]);
            packs = packs
                .extended(root.path(), blobs, &wanted, timeout)
                .unwrap();
        }
        assert_eq!((packs.count, packs.oids.len()), (1, 3));
        let export = tempfile::tempdir().unwrap();
        init_bare(export.path(), timeout).unwrap();
        packs.link_into(export.path()).unwrap();
        drop(packs.dir.take());
        for (id, bytes) in &history[history.len() - 3..] {
            let mut show = Command::new("git");
            show.arg("--git-dir").arg(export.path());
            show.args(["cat-file", "blob", &packs.oids[id]]);
            let shown = git_command_output_with_timeout(&mut show, None, timeout).unwrap();
            assert_eq!(&shown, bytes);
        }
    }
}
