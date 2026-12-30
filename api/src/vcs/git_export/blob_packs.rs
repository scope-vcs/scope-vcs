use super::{
    BARE_REPO, Blobs, GIT_EXPORT_DIR, MAX_EXPORT_BYTES, MAX_LINKED_BYTES, Names, fast_import,
    private_temp_dir, window::batches,
};
use crate::{
    error::ApiError,
    git::{
        command::init_bare,
        fetch_timing::{self, Phase},
        run_blocking,
    },
    runtime_budgets::LongHistory,
    state::AppState,
    vcs::{access::NativeRepo, storage},
};
use scope_postgres::db::MetadataStore;
use scope_storage::{EncryptedObjectStore, EncryptionKey, FileBackend, ObjectStore as _};
use scope_vcs::ObjectId;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak, atomic::AtomicBool},
    time::{Duration, Instant},
};
use tokio::{fs::File, io::AsyncReadExt as _, sync::Semaphore};
use tracing::Instrument as _;

mod combining;
pub(super) use combining::combine_later;
use combining::combined;

const MAX_PACKS: usize = 16;
const MAX_CONCURRENT_FILLS: usize = 8;
const IDLE: Duration = Duration::from_secs(15 * 60);
const SEAL_WITHIN: Duration = Duration::from_secs(5 * 60);
const SWEEP_INTERVAL: Duration = Duration::from_secs(60);
const SEALED_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
const SEALED_PART_BYTES: u64 = 16 * 1024 * 1024;
const SEALED_OIDS: &str = "oids";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Scope {
    repo_id: String,
    view: String,
    incarnation_id: String,
    policy_digest: String,
    request_id: Option<String>,
}

impl Scope {
    pub(super) fn main(repo: &NativeRepo) -> Self {
        Self {
            repo_id: repo.repo_id.clone(),
            view: repo.view.as_str().to_string(),
            incarnation_id: repo.incarnation_id.clone(),
            policy_digest: repo.policy_digest.clone(),
            request_id: None,
        }
    }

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
    being_combined: AtomicBool,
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
        if packs.count <= MAX_PACKS && packs.bytes <= MAX_LINKED_BYTES {
            return Ok(packs);
        }
        let mut oids = packs.oids.clone();
        oids.retain(|id, _| wanted.contains_key(id));
        let combined = packs.combined(root, (oids, &Names::new()), timeout);
        Ok(combined.unwrap_or(packs))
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
            being_combined: AtomicBool::new(false),
        })
    }
}

fn pack_dir(repo: &Path) -> std::path::PathBuf {
    repo.join("objects").join("pack")
}

struct SealedPacks {
    _dir: tempfile::TempDir,
    store: EncryptedObjectStore,
    files: Vec<(String, usize)>,
    bytes: u64,
}

impl SealedPacks {
    async fn seal(packs: &Packs) -> Result<Option<Self>, ApiError> {
        let Some(source) = &packs.dir else {
            return Ok(None);
        };
        let root = source.path().parent().unwrap_or(source.path());
        let dir = private_temp_dir(root)?;
        let mut key = [0; 32];
        getrandom::fill(&mut key).map_err(ApiError::internal)?;
        let store = EncryptedObjectStore::new(
            Arc::new(FileBackend::new(dir.path()).map_err(ApiError::internal)?),
            EncryptionKey::new("idle-git-packs", key).map_err(ApiError::internal)?,
        );
        let oids = serde_json::to_vec(&packs.oids).map_err(ApiError::internal)?;
        store
            .put(SEALED_OIDS, oids)
            .await
            .map_err(ApiError::internal)?;
        let mut files = Vec::new();
        for file in std::fs::read_dir(pack_dir(&source.path().join(BARE_REPO)))
            .map_err(ApiError::internal)?
        {
            let file = file.map_err(ApiError::internal)?;
            let name = file.file_name().to_string_lossy().into_owned();
            let mut reader = File::open(file.path()).await.map_err(ApiError::internal)?;
            let mut parts = 0;
            loop {
                let mut part = Vec::new();
                (&mut reader)
                    .take(SEALED_PART_BYTES)
                    .read_to_end(&mut part)
                    .await
                    .map_err(ApiError::internal)?;
                if part.is_empty() {
                    break;
                }
                store
                    .put(&part_key(&name, parts), part)
                    .await
                    .map_err(ApiError::internal)?;
                parts += 1;
            }
            files.push((name, parts));
        }
        Ok(Some(Self {
            _dir: dir,
            store,
            files,
            bytes: packs.bytes,
        }))
    }

    async fn open(&self, root: &Path, timeout: Duration) -> Result<Packs, ApiError> {
        let dir = private_temp_dir(root)?;
        let repo = dir.path().join(BARE_REPO);
        let target = pack_dir(&repo);
        run_blocking(move || init_bare(&repo, timeout)).await?;
        for (name, parts) in &self.files {
            let mut file = File::create_new(target.join(name))
                .await
                .map_err(ApiError::internal)?;
            for part in 0..*parts {
                self.store
                    .read_to(&part_key(name, part), SEALED_PART_BYTES, &mut file)
                    .await
                    .map_err(ApiError::internal)?;
            }
        }
        let mut oids = Vec::new();
        self.store
            .read_to(SEALED_OIDS, u64::MAX, &mut oids)
            .await
            .map_err(ApiError::internal)?;
        let oids = serde_json::from_slice(&oids).map_err(ApiError::internal)?;
        Packs::of(dir, oids)
    }
}

fn part_key(name: &str, part: usize) -> String {
    format!("{name}.{part}")
}

type Fill = Arc<tokio::sync::Mutex<()>>;

struct Entry {
    packs: Arc<Packs>,
    sealed: Option<Arc<SealedPacks>>,
    fill: Fill,
    used: Instant,
}

impl Entry {
    fn bytes(&self) -> u64 {
        self.packs.bytes + self.sealed.as_ref().map_or(0, |sealed| sealed.bytes)
    }
}

#[derive(Default)]
struct Entries {
    scopes: HashMap<Scope, Entry>,
    sweeping: bool,
}

impl Entries {
    fn holding(&mut self, scope: &Scope, packs: &Arc<Packs>) -> Option<&mut Entry> {
        let entry = self.scopes.get_mut(scope)?;
        Arc::ptr_eq(&entry.packs, packs).then_some(entry)
    }
}

pub(crate) struct BlobPacks {
    max_bytes: u64,
    fills: Semaphore,
    combining: Semaphore,
    entries: Mutex<Entries>,
}

impl BlobPacks {
    pub(crate) fn new(max_bytes: u64) -> Self {
        Self {
            max_bytes,
            fills: Semaphore::new(MAX_CONCURRENT_FILLS),
            combining: Semaphore::new(1),
            entries: Mutex::default(),
        }
    }

    fn entries(&self) -> MutexGuard<'_, Entries> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn open(&self, scope: &Scope, start_sweep: impl FnOnce()) -> (Arc<Packs>, Fill) {
        let mut entries = self.entries();
        let entry = entries
            .scopes
            .entry(scope.clone())
            .or_insert_with(|| Entry {
                packs: Arc::default(),
                sealed: None,
                fill: Arc::default(),
                used: Instant::now(),
            });
        entry.used = Instant::now();
        let opened = (entry.packs.clone(), entry.fill.clone());
        if !std::mem::replace(&mut entries.sweeping, true) {
            start_sweep();
        }
        opened
    }

    fn publish(&self, scope: &Scope, packs: &Arc<Packs>) {
        let mut dropped = Vec::new();
        let mut entries = self.entries();
        if let Some(entry) = entries.scopes.get_mut(scope) {
            let replaced = (
                std::mem::replace(&mut entry.packs, packs.clone()),
                entry.sealed.take(),
            );
            dropped.push(replaced);
        }
        let superseded = |found: &Scope, _: &mut Entry| found.superseded_by(scope);
        dropped.extend(
            entries
                .scopes
                .extract_if(superseded)
                .map(|(_, entry)| (entry.packs, entry.sealed)),
        );
        let mut bytes = entries.scopes.values().map(Entry::bytes).sum::<u64>();
        while bytes > self.max_bytes {
            let oldest = entries
                .scopes
                .iter()
                .filter(|(_, entry)| entry.bytes() > 0)
                .min_by_key(|(_, entry)| entry.used)
                .map(|(scope, _)| scope.clone());
            let Some(entry) = oldest.and_then(|scope| entries.scopes.remove(&scope)) else {
                break;
            };
            bytes = bytes.saturating_sub(entry.bytes());
            dropped.push((entry.packs, entry.sealed));
        }
        drop(entries);
    }

    fn keep_sealed(&self, scope: &Scope, sealed: SealedPacks, used: Instant) {
        if let Some(entry) = self.entries().scopes.get_mut(scope)
            && entry.bytes() == 0
        {
            entry.sealed = Some(Arc::new(sealed));
            entry.used = used;
        }
    }

    fn sealed(&self, scope: &Scope) -> Option<Arc<SealedPacks>> {
        self.entries().scopes.get(scope)?.sealed.clone()
    }

    pub(crate) async fn forget_deleted(&self, metadata: &MetadataStore) {
        let known = self
            .entries()
            .scopes
            .keys()
            .map(|scope| (scope.repo_id.clone(), scope.incarnation_id.clone()))
            .collect::<BTreeSet<_>>();
        for (repo_id, incarnation_id) in known {
            let Ok(found) = metadata.repositories().repository_record(&repo_id).await else {
                continue;
            };
            if found.is_some_and(|found| found.incarnation().incarnation_id() == incarnation_id) {
                continue;
            }
            let deleted = |scope: &Scope, _: &mut Entry| {
                scope.repo_id == repo_id && scope.incarnation_id == incarnation_id
            };
            let dropped = self
                .entries()
                .scopes
                .extract_if(deleted)
                .collect::<Vec<_>>();
            drop(dropped);
        }
    }

    fn next_to_seal(&self, idle: Duration, lifetime: Duration) -> Option<(Scope, Arc<Packs>)> {
        let mut entries = self.entries();
        let expired = |_: &Scope, entry: &mut Entry| {
            let unused = entry.used.elapsed();
            unused >= lifetime
                || (unused >= idle && entry.bytes() == 0)
                || (unused >= idle + SEAL_WITHIN && entry.packs.bytes > 0)
        };
        let dropped = entries.scopes.extract_if(expired).collect::<Vec<_>>();
        let next = entries
            .scopes
            .iter()
            .filter(|(_, entry)| entry.used.elapsed() >= idle && entry.packs.bytes > 0)
            .min_by_key(|(_, entry)| entry.used)
            .map(|(scope, entry)| (scope.clone(), entry.packs.clone()));
        drop(entries);
        drop(dropped);
        next
    }

    fn replace_idle(
        &self,
        scope: &Scope,
        packs: &Arc<Packs>,
        (sealed, idle): (Option<SealedPacks>, Duration),
    ) {
        if let Some(entry) = self.entries().holding(scope, packs)
            && entry.used.elapsed() >= idle
        {
            entry.packs = Arc::default();
            entry.sealed = sealed.map(Arc::new);
        }
    }

    pub(crate) async fn expire(&self, idle: Duration, lifetime: Duration) -> bool {
        while let Some((scope, packs)) = self.next_to_seal(idle, lifetime) {
            let sealed = SealedPacks::seal(&packs).await.unwrap_or_else(|error| {
                tracing::warn!(
                    error = error.operator_diagnostic(),
                    "dropping idle Git blob packs that could not be sealed"
                );
                None
            });
            self.replace_idle(&scope, &packs, (sealed, idle));
        }
        let mut entries = self.entries();
        entries.sweeping = !entries.scopes.is_empty();
        entries.sweeping
    }
}

async fn sweep(packs: Weak<BlobPacks>, metadata: MetadataStore) {
    loop {
        tokio::time::sleep(SWEEP_INTERVAL).await;
        let Some(packs) = packs.upgrade() else {
            return;
        };
        if !packs.expire(IDLE, SEALED_LIFETIME).await {
            return;
        }
        packs.forget_deleted(&metadata).await;
    }
}

fn opened(state: &AppState, scope: &Scope) -> (Arc<Packs>, Fill) {
    state.blob_packs.open(scope, || {
        let packs = Arc::downgrade(&state.blob_packs);
        tokio::spawn(sweep(packs, state.metadata.clone()));
    })
}

pub(super) async fn packed(
    state: &AppState,
    repo: &NativeRepo,
    request_id: Option<&str>,
    (wanted, long_history): (BTreeMap<ObjectId, u64>, Option<Arc<LongHistory>>),
) -> Result<Arc<Packs>, ApiError> {
    if wanted.is_empty() {
        return Ok(Arc::default());
    }
    let published_only = request_id.is_none();
    if state.blob_packs.max_bytes == 0 {
        let wanted = (wanted, published_only);
        return filled(state, repo, Arc::default(), wanted, None).await;
    }
    let scope = Scope {
        request_id: request_id.map(str::to_string),
        ..Scope::main(repo)
    };
    let (packs, fill) = opened(state, &scope);
    if packs.holds(wanted.keys()) {
        return Ok(packs);
    }
    let (state, repo) = (state.clone(), repo.clone());
    let filling = async move {
        let _filling = match long_history {
            Some(_) => None,
            None => Some(fill.lock().await),
        };
        let _slot = state
            .blob_packs
            .fills
            .acquire()
            .await
            .map_err(ApiError::internal)?;
        let (mut packs, _) = opened(&state, &scope);
        if let Some(sealed) = state.blob_packs.sealed(&scope) {
            let root = state.data_dir.join(GIT_EXPORT_DIR);
            let timeout = state.runtime_budgets.git_command_timeout();
            match sealed.open(&root, timeout).await {
                Ok(opened) => packs = Arc::new(opened),
                Err(error) => tracing::warn!(
                    error = error.operator_diagnostic(),
                    "rebuilding Git blob packs that could not be unsealed"
                ),
            }
            state.blob_packs.publish(&scope, &packs);
        }
        if packs.holds(wanted.keys()) {
            return Ok(packs);
        }
        let packs = filled(&state, &repo, packs, (wanted, published_only), None).await?;
        if long_history.is_none() {
            state.blob_packs.publish(&scope, &packs);
        }
        Ok(packs)
    };
    tokio::spawn(fetch_timing::inherit(filling).in_current_span())
        .await
        .map_err(|error| ApiError::internal_message(format!("packing Git blobs failed: {error}")))?
}

pub(super) async fn prepare(
    state: &AppState,
    repo: &NativeRepo,
    (wanted, names): (BTreeMap<ObjectId, u64>, Names),
    (used, deadline): (Instant, Instant),
) -> Result<BTreeMap<ObjectId, String>, ApiError> {
    if wanted.is_empty() || state.blob_packs.max_bytes == 0 {
        return Ok(BTreeMap::new());
    }
    let wanted = (wanted, true);
    let mut packs = filled(state, repo, Arc::default(), wanted, Some(deadline)).await?;
    if packs.count > 1 {
        let timeout = deadline.saturating_duration_since(Instant::now()) / 2;
        let combined = combined(state, &packs, names, timeout).await;
        packs = combined.map_or(packs, Arc::new);
    }
    let oids = packs.oids.clone();
    let Some(sealed) = SealedPacks::seal(&packs).await? else {
        return Ok(oids);
    };
    let scope = Scope::main(repo);
    opened(state, &scope);
    state.blob_packs.keep_sealed(&scope, sealed, used);
    Ok(oids)
}

async fn filled(
    state: &AppState,
    repo: &NativeRepo,
    mut packs: Arc<Packs>,
    (wanted, published_only): (BTreeMap<ObjectId, u64>, bool),
    deadline: Option<Instant>,
) -> Result<Arc<Packs>, ApiError> {
    let missing = wanted
        .iter()
        .filter(|(id, _)| !packs.oids.contains_key(*id));
    let batches = batches(missing, MAX_EXPORT_BYTES);
    let wanted = Arc::new(wanted);
    fetch_timing::path("full");
    for missing in batches {
        let blobs =
            storage::load_objects(state, repo, &missing, MAX_EXPORT_BYTES, published_only).await?;
        if let Some(lost) = missing.iter().find(|id| !blobs.contains_key(id)) {
            return Err(ApiError::internal_message(format!(
                "native object {lost} is missing from storage"
            )));
        }
        let root = state.data_dir.join(GIT_EXPORT_DIR);
        let timeout = match deadline {
            Some(deadline) => deadline.saturating_duration_since(Instant::now()) / 2,
            None => state.runtime_budgets.git_command_timeout(),
        };
        let wanted = wanted.clone();
        fetch_timing::phase(Phase::Materialize);
        let extend = move || packs.extended(&root, blobs, &wanted, timeout).map(Arc::new);
        packs = run_blocking(extend).await?;
        fetch_timing::phase(Phase::Metadata);
    }
    Ok(packs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::command::git_command_output_with_timeout;
    use std::process::Command;

    fn scope(view: &str, digest: &str) -> Scope {
        Scope {
            repo_id: "repo".into(),
            view: view.into(),
            incarnation_id: "inc".into(),
            policy_digest: digest.into(),
            request_id: None,
        }
    }

    fn sized(root: &Path, bytes: u64) -> Arc<Packs> {
        let dir = private_temp_dir(root).unwrap();
        std::fs::create_dir_all(pack_dir(&dir.path().join(BARE_REPO))).unwrap();
        Arc::new(Packs {
            dir: Some(dir),
            bytes,
            ..Packs::default()
        })
    }

    #[tokio::test]
    async fn packs_leave_disk_when_superseded_over_budget_or_idle() {
        let root = tempfile::tempdir().unwrap();
        let cache = BlobPacks::new(100);
        let held = |scope: &Scope| {
            let entries = cache.entries();
            entries.scopes.get(scope).map(Entry::bytes)
        };
        let publish = |scope: &Scope, bytes| {
            cache.open(scope, || {});
            cache.publish(scope, &sized(root.path(), bytes));
        };
        let (old, public) = (scope("private", "old"), scope("public", "old"));
        publish(&old, 40);
        publish(&public, 40);
        let new = scope("private", "new");
        publish(&new, 40);
        assert_eq!((held(&old), held(&public)), (None, Some(40)));
        cache.open(&public, || {});
        let internal = scope("internal", "new");
        publish(&internal, 40);
        assert_eq!((held(&new), held(&public)), (None, Some(40)));
        assert!(cache.expire(Duration::ZERO, Duration::MAX).await);
        assert!(cache.sealed(&public).is_some() && cache.sealed(&internal).is_some());
        publish(&new, 40);
        let kept = [&public, &internal, &new].map(held);
        assert_eq!(kept, [None, Some(40), Some(40)]);
        publish(&internal, 40);
        for (scope, unused) in [(&new, IDLE), (&internal, IDLE + SEAL_WITHIN)] {
            let mut entries = cache.entries();
            let entry = entries.scopes.get_mut(scope).unwrap();
            entry.used = Instant::now().checked_sub(unused).unwrap();
        }
        assert!(cache.expire(IDLE, Duration::MAX).await);
        assert!(cache.sealed(&new).is_some());
        assert_eq!(held(&internal), None);
        assert!(!cache.expire(Duration::ZERO, Duration::ZERO).await);
        assert_eq!(held(&new), None);
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_late_combine_replaces_only_the_packs_it_was_made_from() {
        let root = tempfile::tempdir().unwrap();
        let cache = BlobPacks::new(u64::MAX);
        let (private, public) = (scope("private", "rules"), scope("public", "rules"));
        let [old, newer, other] = [1, 2, 4].map(|bytes| sized(root.path(), bytes));
        for (scope, packs) in [(&private, &old), (&public, &other), (&private, &newer)] {
            cache.open(scope, || {});
            cache.publish(scope, packs);
        }
        let combined = |bytes| Arc::into_inner(sized(root.path(), bytes)).unwrap();
        let held = || [&private, &public].map(|scope| cache.entries().scopes[scope].bytes());
        cache.replace(&private, &old, combined(8));
        assert_eq!(held(), [2, 4]);
        cache.replace(&private, &newer, combined(16));
        assert_eq!(held(), [16, 4]);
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
        let shared = pack_dir(&packs.dir.as_ref().unwrap().path().join(BARE_REPO));
        let untouched = || std::fs::metadata(&shared).unwrap().modified().unwrap();
        let before = untouched();
        let copied = (packs.oids.clone(), &Names::new());
        packs.combined(root.path(), copied, timeout).unwrap();
        assert_eq!(untouched(), before);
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
