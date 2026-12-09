use crate::{
    config::{
        NativeHistoryWindow, data_dir, git_cache_max_bytes_from_env, git_repo_root,
        native_vcs_enabled_from_env, native_vcs_history_window_from_env,
    },
    git::repository_engine::RepositoryEngine,
    media_grants::MediaTokenSigner,
    object_store_config::{encryption_key_from_env, s3_backend_from_env},
    persistence::ensure_private_dir,
    push_intents::push_intent_signing_key,
    runtime_budgets::{BudgetedObjectStore, RuntimeBudgets},
};
use scope_media_storage::{MediaStorage, MediaStorageSettings};
use scope_service_runtime::env;
use scope_storage::{
    EncryptedObjectStore, EncryptionKey, GitSegmentStore, ObjectBackend, ObjectStore,
};
use scope_vcs::MasterKey;
use std::{path::PathBuf, sync::Arc};
use tokio::sync::Semaphore;

const VCS_MASTER_KEY_VERSION: u32 = 1;
const MAX_MEDIA_STORAGE_OPERATIONS_ENV: &str = "SCOPE_MEDIA_MAX_STORAGE_OPERATIONS";
const MAX_MEDIA_CONCURRENT_UPLOADS_ENV: &str = "SCOPE_MEDIA_MAX_CONCURRENT_UPLOADS";
const MAX_MEDIA_CONCURRENT_READS_ENV: &str = "SCOPE_MEDIA_MAX_CONCURRENT_READS";
const DEFAULT_MEDIA_STORAGE_OPERATIONS: usize = 32;
const DEFAULT_MEDIA_CONCURRENT_UPLOADS: usize = 16;
const DEFAULT_MEDIA_CONCURRENT_READS: usize = 64;

pub(crate) struct MediaRuntime {
    pub(crate) storage: MediaStorage,
    pub(crate) tokens: MediaTokenSigner,
    pub(crate) upload_slots: Arc<Semaphore>,
    pub(crate) read_slots: Arc<Semaphore>,
}

impl MediaRuntime {
    fn from_env(
        source: &StorageSource,
        #[cfg_attr(not(feature = "local-dev"), expect(unused_variables))]
        data_dir: &std::path::Path,
        raw_root_key: &[u8; 32],
    ) -> anyhow::Result<Self> {
        let storage_operations =
            env::bounded_positive(env::var, MAX_MEDIA_STORAGE_OPERATIONS_ENV, 1024)?
                .unwrap_or(DEFAULT_MEDIA_STORAGE_OPERATIONS);
        let uploads = env::bounded_positive(env::var, MAX_MEDIA_CONCURRENT_UPLOADS_ENV, 512)?
            .unwrap_or(DEFAULT_MEDIA_CONCURRENT_UPLOADS);
        let reads = env::bounded_positive(env::var, MAX_MEDIA_CONCURRENT_READS_ENV, 1024)?
            .unwrap_or(DEFAULT_MEDIA_CONCURRENT_READS);

        let storage = match source {
            StorageSource::S3 => MediaStorageSettings::from_env()?.connect(storage_operations)?,
            #[cfg(feature = "local-dev")]
            StorageSource::Filesystem => {
                if crate::config::non_empty_env("SCOPE_MEDIA_ENCRYPTION_KEY").is_some() {
                    MediaStorageSettings::from_env()?.connect(storage_operations)?
                } else {
                    let backend = Arc::new(scope_storage::FileBackend::new(
                        data_dir.join("media-objects"),
                    )?);
                    MediaStorage::encrypted(backend, *raw_root_key, storage_operations)?
                }
            }
        };
        let tokens = MediaTokenSigner::derive(raw_root_key)?;
        Ok(Self {
            storage,
            tokens,
            upload_slots: Arc::new(Semaphore::new(uploads)),
            read_slots: Arc::new(Semaphore::new(reads)),
        })
    }

    #[cfg(test)]
    fn for_tests() -> Self {
        Self {
            storage: MediaStorage::encrypted(
                Arc::new(scope_storage::MemoryBackend::default()),
                [11_u8; 32],
                DEFAULT_MEDIA_STORAGE_OPERATIONS,
            )
            .unwrap(),
            tokens: MediaTokenSigner::derive(&[7_u8; 32]).unwrap(),
            upload_slots: Arc::new(Semaphore::new(DEFAULT_MEDIA_CONCURRENT_UPLOADS)),
            read_slots: Arc::new(Semaphore::new(DEFAULT_MEDIA_CONCURRENT_READS)),
        }
    }
}

pub(crate) struct NativeVcsRuntime {
    pub(crate) enabled: bool,
    pub(crate) master_key: Arc<MasterKey>,
    pub(crate) object_backend: Arc<dyn ObjectBackend>,
    pub(crate) history_window: NativeHistoryWindow,
}

impl NativeVcsRuntime {
    fn new(
        enabled: bool,
        raw_key: &[u8; 32],
        object_backend: Arc<dyn ObjectBackend>,
        history_window: NativeHistoryWindow,
    ) -> Self {
        Self {
            enabled,
            master_key: Arc::new(MasterKey::derive_from_root(raw_key, VCS_MASTER_KEY_VERSION)),
            object_backend,
            history_window,
        }
    }
}

pub(crate) enum StorageSource {
    S3,
    #[cfg(feature = "local-dev")]
    Filesystem,
}

pub(crate) struct StorageRuntime {
    pub(crate) data_dir: Arc<PathBuf>,
    pub(crate) object_store: Arc<dyn ObjectStore>,
    pub(crate) git_segment_store: Arc<GitSegmentStore>,
    pub(crate) runtime_budgets: Arc<RuntimeBudgets>,
    pub(crate) repository_engine: Arc<RepositoryEngine>,
    pub(crate) push_intent_signing_key: Arc<[u8]>,
    pub(crate) native_vcs: NativeVcsRuntime,
    pub(crate) media: MediaRuntime,
    #[cfg(test)]
    pub(crate) test_object_backend: Arc<scope_storage::MemoryBackend>,
    #[cfg(test)]
    pub(crate) test_data_dir: Option<Arc<tempfile::TempDir>>,
}

impl StorageRuntime {
    pub(crate) fn from_env(source: StorageSource) -> anyhow::Result<Self> {
        let data_dir = data_dir(&git_repo_root());
        ensure_private_dir(&data_dir)
            .map_err(|error| anyhow::anyhow!(error.into_operator_diagnostic()))?;
        let raw_key = encryption_key_from_env()?;
        let key = EncryptionKey::new("primary", raw_key)?;
        let backend: Arc<dyn ObjectBackend> = match source {
            StorageSource::S3 => s3_backend_from_env()?,
            #[cfg(feature = "local-dev")]
            StorageSource::Filesystem => {
                crate::object_store_config::file_backend_from_env(&data_dir.join("objects"))?
            }
        };
        let git_segment_store = GitSegmentStore::new(
            backend.clone(),
            key.clone(),
            scope_storage::GitSegmentStoreConfig::from_env(data_dir.join("git-segments"))?,
        )?;
        let enabled = native_vcs_enabled_from_env();
        let history_window = if enabled {
            native_vcs_history_window_from_env().map_err(|error| {
                anyhow::anyhow!("native VCS history retention is invalid: {error}")
            })?
        } else {
            NativeHistoryWindow::default()
        };
        let native_vcs = NativeVcsRuntime::new(enabled, &raw_key, backend.clone(), history_window);
        let media = MediaRuntime::from_env(&source, &data_dir, &raw_key)?;
        Self::new(StorageRuntimeParts {
            data_dir,
            object_store: Arc::new(EncryptedObjectStore::new(backend, key)),
            git_segment_store,
            runtime_budgets: RuntimeBudgets::from_env()?,
            git_cache_max_bytes: git_cache_max_bytes_from_env()?,
            push_intent_signing_key: push_intent_signing_key(&raw_key)
                .map_err(|error| anyhow::anyhow!(error.into_operator_diagnostic()))?,
            native_vcs,
            media,
        })
    }

    #[cfg(test)]
    pub(crate) fn for_tests() -> Self {
        use scope_storage::{GitSegmentStoreConfig, MemoryBackend};
        let object_backend = Arc::new(MemoryBackend::default());
        let test_data_dir = crate::persistence::test_data_dir();
        let data_dir = test_data_dir.path().to_path_buf();
        let git_segment_store = GitSegmentStore::new(
            Arc::new(MemoryBackend::default()),
            EncryptionKey::new("test", [9_u8; 32]).unwrap(),
            GitSegmentStoreConfig::new(data_dir.join("git-segments")),
        )
        .unwrap();
        let object_store = Arc::new(EncryptedObjectStore::new(
            object_backend.clone(),
            EncryptionKey::new("test", [7_u8; 32]).unwrap(),
        ));
        let mut storage = Self::new(StorageRuntimeParts {
            data_dir,
            object_store,
            git_segment_store,
            runtime_budgets: RuntimeBudgets::from_config(Default::default()),
            git_cache_max_bytes: crate::config::DEFAULT_GIT_CACHE_MAX_BYTES,
            push_intent_signing_key: Arc::from(b"scope-test-push-intent-signing-key".as_slice()),
            native_vcs: NativeVcsRuntime::new(
                false,
                &[7_u8; 32],
                object_backend.clone(),
                NativeHistoryWindow::default(),
            ),
            media: MediaRuntime::for_tests(),
        })
        .unwrap();
        storage.test_object_backend = object_backend;
        storage.test_data_dir = Some(test_data_dir);
        storage
    }

    fn new(parts: StorageRuntimeParts) -> anyhow::Result<Self> {
        let StorageRuntimeParts {
            data_dir,
            object_store,
            git_segment_store,
            runtime_budgets,
            git_cache_max_bytes,
            push_intent_signing_key,
            native_vcs,
            media,
        } = parts;
        let runtime_budgets = Arc::new(runtime_budgets);
        let object_store = Arc::new(BudgetedObjectStore::new(
            object_store,
            runtime_budgets.clone(),
        ));
        let git_segment_store = Arc::new(git_segment_store);
        let repository_engine = RepositoryEngine::new(
            data_dir.join("git-cache"),
            git_cache_max_bytes,
            git_segment_store.clone(),
        )
        .map_err(|error| anyhow::anyhow!(error.into_operator_diagnostic()))?;
        Ok(Self {
            data_dir: Arc::new(data_dir),
            object_store,
            git_segment_store,
            runtime_budgets,
            repository_engine,
            push_intent_signing_key,
            native_vcs,
            media,
            #[cfg(test)]
            test_object_backend: Arc::new(scope_storage::MemoryBackend::default()),
            #[cfg(test)]
            test_data_dir: None,
        })
    }
}

struct StorageRuntimeParts {
    data_dir: PathBuf,
    object_store: Arc<dyn ObjectStore>,
    git_segment_store: GitSegmentStore,
    runtime_budgets: RuntimeBudgets,
    git_cache_max_bytes: usize,
    push_intent_signing_key: Arc<[u8]>,
    native_vcs: NativeVcsRuntime,
    media: MediaRuntime,
}
