#[cfg(test)]
use crate::git::command::run_git_output;
use crate::{
    error::ApiError,
    git::{
        batch_reader::GitBlobReaders,
        command::{git_ref_listing, run_git},
        storage::{
            REQUEST_OBJECT_SHELF, REQUEST_STORE, remove_dir_if_exists, repository_storage_key,
            request_object_shelf_prefix,
        },
    },
    persistence::ensure_private_dir,
};
use scope_domain::repository::RepositoryIncarnation;
use scope_git::DEFAULT_GIT_BRANCH;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    ops::Deref,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

mod coordinator;
pub(crate) use coordinator::{GitDerivedCacheCoordinator, GitDerivedCacheNamespace};

const STALE_MATERIALIZATION_MAX_IDLE: Duration = Duration::from_secs(30 * 60);
const STALE_MATERIALIZATION_SWEEP_INTERVAL: Duration = Duration::from_secs(60);
const REPOSITORY_GIT_CACHE_TOUCH_INTERVAL: Duration = Duration::from_secs(60);
const APPLIED_FRONTIER_FILE: &str = "scope-cache-applied-frontier";
const LAST_USED_FILE: &str = "scope-cache-last-used";

pub(crate) struct RepositoryGitCache {
    root: PathBuf,
    max_bytes: usize,
    blob_readers: Arc<GitBlobReaders>,
    index: Arc<Mutex<CacheIndex>>,
}

#[derive(Default)]
struct CacheIndex {
    repositories: BTreeMap<PathBuf, IndexedRepository>,
    swept_at: Option<Instant>,
}

struct IndexedRepository {
    size_bytes: u64,
    last_used: SystemTime,
    changes: u64,
    measured_changes: u64,
}

impl CacheIndex {
    fn note_use(index: &Weak<Mutex<Self>>, path: &Path) {
        let Some(index) = index.upgrade() else {
            return;
        };
        index
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .repositories
            .entry(path.to_path_buf())
            .and_modify(|repository| {
                repository.last_used = SystemTime::now();
                repository.changes += 1;
            })
            .or_insert(IndexedRepository {
                size_bytes: 0,
                last_used: SystemTime::now(),
                changes: 1,
                measured_changes: 0,
            });
    }
}

pub(crate) struct GitRepoHandle {
    path: PathBuf,
    _lease: RepositoryGitCacheLease,
    temporary: Option<Arc<tempfile::TempDir>>,
    dependencies: Vec<GitRepoHandle>,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
struct AppliedRepositoryFrontier {
    version: u8,
    incarnation: RepositoryIncarnation,
    push_sequence: u64,
}

struct RepositoryGitCacheLease {
    path: PathBuf,
    index: Weak<Mutex<CacheIndex>>,
}

fn cache_users() -> &'static Mutex<BTreeMap<PathBuf, usize>> {
    static USERS: OnceLock<Mutex<BTreeMap<PathBuf, usize>>> = OnceLock::new();
    USERS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

impl RepositoryGitCache {
    pub(crate) fn new(root: PathBuf, max_bytes: usize) -> Result<Arc<Self>, ApiError> {
        if max_bytes == 0 {
            return Err(ApiError::internal_message(
                "repository Git cache byte budget must be greater than zero",
            ));
        }
        ensure_private_dir(&root)?;
        let registry = Arc::new(Self {
            root,
            max_bytes,
            blob_readers: GitBlobReaders::new(),
            index: Arc::default(),
        });
        registry.prune()?;
        Ok(registry)
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn blob_readers(&self) -> &GitBlobReaders {
        &self.blob_readers
    }

    pub(crate) fn path_for(&self, incarnation: &RepositoryIncarnation) -> PathBuf {
        self.root
            .join(format!("repo-{}.git", repository_storage_key(incarnation)))
    }

    pub(crate) fn lease(
        self: &Arc<Self>,
        incarnation: &RepositoryIncarnation,
    ) -> Result<GitRepoHandle, ApiError> {
        self.lease_path(self.path_for(incarnation))
    }

    pub(crate) fn lease_derived(
        self: &Arc<Self>,
        path: PathBuf,
    ) -> Result<GitRepoHandle, ApiError> {
        self.derived(&path)?;
        self.lease_path(path)
    }

    fn lease_path(&self, path: PathBuf) -> Result<GitRepoHandle, ApiError> {
        {
            let mut users = cache_users().lock().map_err(|_| {
                ApiError::internal_message("repository Git cache registry is poisoned")
            })?;
            touch_if_materialized(&path)?;
            *users.entry(path.clone()).or_default() += 1;
        }
        let index = Arc::downgrade(&self.index);
        CacheIndex::note_use(&index, &path);
        Ok(GitRepoHandle {
            path: path.clone(),
            _lease: RepositoryGitCacheLease { path, index },
            temporary: None,
            dependencies: Vec::new(),
        })
    }

    fn index(&self) -> MutexGuard<'_, CacheIndex> {
        self.index.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn evict_derived(&self, path: &Path) -> Result<bool, ApiError> {
        self.derived(path)?;
        self.evict_unleased(path, remove_dir_if_exists)
    }

    fn derived(&self, path: &Path) -> Result<(), ApiError> {
        let is_direct_child = path.parent() == Some(self.root.as_path());
        let is_git_repository = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(".git"));
        if !is_direct_child || !is_git_repository {
            return Err(ApiError::internal_message(
                "derived Git cache path is outside the managed cache root",
            ));
        }
        Ok(())
    }

    pub(crate) fn remove(&self, incarnation: &RepositoryIncarnation) -> Result<bool, ApiError> {
        let shelf_prefix = request_object_shelf_prefix(incarnation);
        let shelves = repository_cache_directories(&self.root)?
            .into_iter()
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(&shelf_prefix))
            });
        let mut removed = true;
        for path in std::iter::once(self.path_for(incarnation)).chain(shelves) {
            removed &= self.evict_unleased(&path, remove_dir_if_exists)?;
        }
        Ok(removed)
    }

    pub(crate) fn usage_bytes(&self) -> Result<u64, ApiError> {
        self.refresh()?;
        self.index()
            .repositories
            .values()
            .try_fold(0_u64, |total, repository| {
                total.checked_add(repository.size_bytes)
            })
            .ok_or_else(|| ApiError::internal_message("repository Git cache size overflow"))
    }

    fn refresh(&self) -> Result<(), ApiError> {
        let on_disk = repository_cache_directories(&self.root)?;
        let measure = {
            let mut index = self.index();
            index.repositories.retain(|path, _| on_disk.contains(path));
            on_disk
                .into_iter()
                .filter_map(|path| match index.repositories.get(&path) {
                    Some(repository) if repository.changes == repository.measured_changes => None,
                    Some(repository) => Some((path, repository.changes)),
                    None => Some((path, 0)),
                })
                .collect::<Vec<_>>()
        };
        for (path, changes) in measure {
            let size_bytes = directory_size(&path)?;
            let mut index = self.index();
            match index.repositories.get_mut(&path) {
                Some(repository) => {
                    repository.size_bytes = size_bytes;
                    repository.measured_changes = changes;
                }
                None => {
                    let last_used = fs::metadata(path.join(LAST_USED_FILE))
                        .or_else(|_| fs::metadata(&path))
                        .and_then(|metadata| metadata.modified())
                        .unwrap_or(SystemTime::UNIX_EPOCH);
                    index.repositories.insert(
                        path,
                        IndexedRepository {
                            size_bytes,
                            last_used,
                            changes: 0,
                            measured_changes: 0,
                        },
                    );
                }
            }
        }
        Ok(())
    }

    pub(crate) fn prune(&self) -> Result<(), ApiError> {
        self.prune_to(self.max_bytes as u64)
    }

    pub(crate) fn prune_to(&self, max_bytes: u64) -> Result<(), ApiError> {
        let sweep = {
            let mut index = self.index();
            let due = index
                .swept_at
                .is_none_or(|swept| swept.elapsed() >= STALE_MATERIALIZATION_SWEEP_INTERVAL);
            if due {
                index.swept_at = Some(Instant::now());
            }
            due
        };
        if sweep {
            self.prune_stale_materializations(SystemTime::now(), STALE_MATERIALIZATION_MAX_IDLE)?;
        }
        self.refresh()?;
        let mut caches = self
            .index()
            .repositories
            .iter()
            .map(|(path, repository)| RepositoryCacheEntry {
                path: path.clone(),
                last_used: repository.last_used,
                size_bytes: repository.size_bytes,
            })
            .collect::<Vec<_>>();
        caches.sort_by_key(|entry| entry.last_used);

        let mut retained_bytes = caches
            .iter()
            .try_fold(0_u64, |total, entry| total.checked_add(entry.size_bytes))
            .ok_or_else(|| ApiError::internal_message("repository Git cache size overflow"))?;
        let mut evicted = BTreeSet::new();
        let mut evicted_bytes = 0_u64;
        for entry in &caches {
            if retained_bytes <= max_bytes
                || evicted.contains(&entry.path)
                || !self.evict_unleased(&entry.path, remove_dir_if_exists)?
            {
                continue;
            }
            for removed in caches.iter().filter(|cache| {
                cache.path == entry.path || depends_on_shelf(&cache.path, &entry.path)
            }) {
                if evicted.insert(removed.path.clone()) {
                    retained_bytes = retained_bytes.saturating_sub(removed.size_bytes);
                    evicted_bytes += removed.size_bytes;
                }
            }
        }
        let evicted_repositories = evicted.len();
        if evicted_repositories > 0 {
            tracing::info!(
                reason = "size_pressure",
                evicted_repositories,
                evicted_bytes,
                retained_bytes,
                max_bytes,
                "repository Git caches evicted"
            );
        }
        Ok(())
    }

    fn evict_unleased(
        &self,
        path: &Path,
        remove: impl Fn(&Path) -> Result<(), ApiError>,
    ) -> Result<bool, ApiError> {
        let mut group = repository_cache_directories(&self.root)?
            .into_iter()
            .filter(|dependent| depends_on_shelf(dependent, path))
            .collect::<Vec<_>>();
        group.push(path.to_path_buf());
        let retired = {
            let users = cache_users().lock().map_err(|_| {
                ApiError::internal_message("repository Git cache registry is poisoned")
            })?;
            if group
                .iter()
                .any(|path| users.get(path).copied().unwrap_or_default() > 0)
            {
                return Ok(false);
            }
            let mut retired = Vec::new();
            for path in group {
                if let Some((canonical, destination)) = retire(&path, "evicting")? {
                    retired.push((path, canonical, destination));
                }
            }
            retired
        };
        for (path, canonical, destination) in retired {
            self.index().repositories.remove(&path);
            self.blob_readers.evict_repository(&canonical);
            remove(&destination)?;
        }
        Ok(true)
    }

    pub(crate) fn replace_materialized(
        &self,
        lease: &GitRepoHandle,
        replacement: &Path,
    ) -> Result<(), ApiError> {
        let path = lease.as_ref();
        let retired = {
            let users = cache_users().lock().map_err(|_| {
                ApiError::internal_message("repository Git cache registry is poisoned")
            })?;
            if users.get(path).copied().unwrap_or_default() > 1 && path.exists() {
                return Err(ApiError::infrastructure_unavailable(
                    "repository Git cache is in use by another reader; retry",
                ));
            }
            let retired = retire(path, "replacing")?;
            if let Err(error) = fs::rename(replacement, path) {
                if let Some((_, retired)) = &retired
                    && let Err(restore) = fs::rename(retired, path)
                {
                    tracing::warn!(%restore, path = %path.display(), "failed to restore a repository Git cache after a failed replacement");
                }
                return Err(ApiError::internal(error));
            }
            retired
        };
        self.index().repositories.remove(path);
        if let Some((canonical, retired)) = retired {
            self.blob_readers.evict_repository(&canonical);
            remove_dir_if_exists(&retired)?;
        }
        Ok(())
    }

    fn prune_stale_materializations(
        &self,
        now: SystemTime,
        max_idle: Duration,
    ) -> Result<(), ApiError> {
        for entry in fs::read_dir(&self.root).map_err(ApiError::internal)? {
            let entry = entry.map_err(ApiError::internal)?;
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !path.is_dir() {
                continue;
            }
            if name.starts_with("fetch-") {
                self.evict_unleased(&path, remove_dir_if_exists)?;
                continue;
            }
            if !name.ends_with(".tmp") {
                continue;
            }
            let modified = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            if now
                .duration_since(modified)
                .is_ok_and(|idle| idle >= max_idle)
            {
                remove_dir_if_exists(&path)?;
            }
        }
        Ok(())
    }
}

pub(crate) fn sanitize_repository_git_cache_repo(
    repo: &Path,
    expected_head: &str,
) -> Result<(), ApiError> {
    let refs = git_ref_listing(
        repo,
        &[],
        "reading refs before repository Git cache synchronization",
    )?;
    let main_ref = format!("refs/heads/{DEFAULT_GIT_BRANCH}");
    let mut found_main = false;
    for (refname, oid) in refs {
        if refname == main_ref {
            if oid != expected_head {
                return Err(ApiError::internal_message(
                    "repository Git cache main ref does not match committed head",
                ));
            }
            found_main = true;
        } else {
            run_git(
                Some(repo),
                &["update-ref", "-d", &refname],
                "removing non-main ref before repository Git cache synchronization",
            )?;
        }
    }
    if !found_main {
        return Err(ApiError::internal_message(
            "repository Git cache is missing the committed main ref",
        ));
    }
    Ok(())
}

pub(crate) fn note_applied_push(
    incarnation: &RepositoryIncarnation,
    path: &Path,
    push_sequence: u64,
) -> Result<(), ApiError> {
    let frontier = AppliedRepositoryFrontier {
        version: 1,
        incarnation: incarnation.clone(),
        push_sequence,
    };
    let bytes = serde_json::to_vec(&frontier).map_err(ApiError::internal)?;
    fs::write(path.join(APPLIED_FRONTIER_FILE), bytes).map_err(ApiError::internal)?;
    touch_if_materialized(path)
}

pub(crate) fn applied_push_sequence(
    incarnation: &RepositoryIncarnation,
    path: &Path,
) -> Option<u64> {
    fs::read(path.join(APPLIED_FRONTIER_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<AppliedRepositoryFrontier>(&bytes).ok())
        .filter(|frontier| frontier.version == 1 && &frontier.incarnation == incarnation)
        .map(|frontier| frontier.push_sequence)
}

impl std::fmt::Debug for GitRepoHandle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GitRepoHandle")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl GitRepoHandle {
    pub(crate) fn temporary(
        directory: tempfile::TempDir,
        dependencies: Vec<GitRepoHandle>,
    ) -> Result<Self, ApiError> {
        let path = directory.path().to_path_buf();
        let mut users = cache_users()
            .lock()
            .map_err(|_| ApiError::internal_message("repository Git cache registry is poisoned"))?;
        *users.entry(path.clone()).or_default() += 1;
        Ok(Self {
            _lease: RepositoryGitCacheLease {
                path: path.clone(),
                index: Weak::new(),
            },
            path,
            temporary: Some(Arc::new(directory)),
            dependencies,
        })
    }

    pub(crate) fn with_dependency(mut self, dependency: GitRepoHandle) -> Self {
        self.dependencies.push(dependency);
        self
    }

    pub(crate) fn share(&self) -> Result<GitRepoHandle, ApiError> {
        {
            let mut users = cache_users().lock().map_err(|_| {
                ApiError::internal_message("repository Git cache registry is poisoned")
            })?;
            *users.entry(self.path.clone()).or_default() += 1;
        }
        Ok(GitRepoHandle {
            path: self.path.clone(),
            _lease: RepositoryGitCacheLease {
                path: self.path.clone(),
                index: self._lease.index.clone(),
            },
            temporary: self.temporary.clone(),
            dependencies: self
                .dependencies
                .iter()
                .map(Self::share)
                .collect::<Result<_, _>>()?,
        })
    }
}

impl Deref for GitRepoHandle {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        &self.path
    }
}

impl AsRef<Path> for GitRepoHandle {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl Drop for RepositoryGitCacheLease {
    fn drop(&mut self) {
        if let Ok(mut users) = cache_users().lock() {
            match users.get_mut(&self.path) {
                Some(count) if *count > 1 => *count -= 1,
                Some(_) => {
                    users.remove(&self.path);
                }
                None => {}
            }
        }
        CacheIndex::note_use(&self.index, &self.path);
        if let Err(error) = touch_if_materialized(&self.path) {
            tracing::warn!(
                path = %self.path.display(),
                error = %error.operator_diagnostic(),
                "failed to prune local repository Git caches"
            );
        }
    }
}

fn touch_if_materialized(path: &Path) -> Result<(), ApiError> {
    if path.is_dir() {
        let marker = path.join(LAST_USED_FILE);
        let touched_recently = fs::metadata(&marker)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|elapsed| elapsed < REPOSITORY_GIT_CACHE_TOUCH_INTERVAL);
        if !touched_recently {
            fs::write(marker, []).map_err(ApiError::internal)?;
        }
    }
    Ok(())
}

fn retire(path: &Path, reason: &str) -> Result<Option<(PathBuf, PathBuf)>, ApiError> {
    static RETIREMENT: AtomicU64 = AtomicU64::new(1);
    let canonical = match path.canonicalize() {
        Ok(canonical) => canonical,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(ApiError::internal(error)),
    };
    let retired = path.with_extension(format!(
        "{reason}.{}.{}.tmp",
        std::process::id(),
        RETIREMENT.fetch_add(1, Ordering::Relaxed),
    ));
    match fs::rename(path, &retired) {
        Ok(()) => Ok(Some((canonical, retired))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(ApiError::internal(error)),
    }
}

fn depends_on_shelf(dependent: &Path, shelf: &Path) -> bool {
    let Some(shelf) = shelf
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix(REQUEST_OBJECT_SHELF))
        .and_then(|name| name.strip_suffix(".git"))
        .filter(|shelf| shelf.split('-').count() == 2)
    else {
        return false;
    };
    dependent
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.starts_with(&format!("{REQUEST_OBJECT_SHELF}{shelf}-"))
                || name.starts_with(&format!("{REQUEST_STORE}{shelf}-"))
        })
}

struct RepositoryCacheEntry {
    path: PathBuf,
    last_used: SystemTime,
    size_bytes: u64,
}

fn repository_cache_directories(root: &Path) -> Result<BTreeSet<PathBuf>, ApiError> {
    let mut caches = BTreeSet::new();
    for entry in fs::read_dir(root).map_err(ApiError::internal)? {
        let entry = entry.map_err(ApiError::internal)?;
        let is_directory = entry.file_type().is_ok_and(|file_type| file_type.is_dir());
        if is_directory && entry.file_name().to_string_lossy().ends_with(".git") {
            caches.insert(entry.path());
        }
    }
    Ok(caches)
}

fn directory_size(root: &Path) -> Result<u64, ApiError> {
    let mut total = 0_u64;
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(ApiError::internal(error)),
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(ApiError::internal(error)),
            };
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(ApiError::internal(error)),
            };
            if metadata.is_dir() {
                pending.push(entry.path());
            } else if metadata.is_file() {
                total = total.checked_add(metadata.len()).ok_or_else(|| {
                    ApiError::internal_message("repository Git cache size overflow")
                })?;
            }
        }
    }
    Ok(total)
}

#[cfg(test)]
mod tests;
