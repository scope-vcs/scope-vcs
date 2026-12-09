use crate::{
    config::{NativeHistoryWindow, data_dir, git_repo_root, native_vcs_history_window_from_env},
    media_grants::MediaTokenSigner,
    object_store_config::{encryption_key_from_env, s3_backend_from_env},
    persistence::ensure_private_dir,
    runtime_budgets::{BudgetedObjectStore, RuntimeBudgets},
};
use scope_media_storage::{MediaStorage, MediaStorageSettings};
use scope_service_runtime::env;
use scope_storage::{EncryptedObjectStore, EncryptionKey, ObjectBackend, ObjectStore};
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
    pub(crate) master_key: Arc<MasterKey>,
    pub(crate) object_backend: Arc<dyn ObjectBackend>,
    pub(crate) history_window: NativeHistoryWindow,
}

impl NativeVcsRuntime {
    fn new(
        raw_key: &[u8; 32],
        object_backend: Arc<dyn ObjectBackend>,
        history_window: NativeHistoryWindow,
    ) -> Self {
        Self {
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
    pub(crate) runtime_budgets: Arc<RuntimeBudgets>,
    pub(crate) cursor_signing_key: Arc<[u8]>,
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
        discard_stale_git_dirs(&data_dir);
        let history_window = native_vcs_history_window_from_env()
            .map_err(|error| anyhow::anyhow!("native VCS history retention is invalid: {error}"))?;
        let native_vcs = NativeVcsRuntime::new(&raw_key, backend.clone(), history_window);
        let media = MediaRuntime::from_env(&source, &data_dir, &raw_key)?;
        Ok(Self::new(StorageRuntimeParts {
            data_dir,
            object_store: Arc::new(EncryptedObjectStore::new(backend, key)),
            runtime_budgets: RuntimeBudgets::from_env()?,
            cursor_signing_key: cursor_signing_key(&raw_key)?,
            native_vcs,
            media,
        }))
    }

    #[cfg(test)]
    pub(crate) fn for_tests() -> Self {
        use scope_storage::MemoryBackend;
        let object_backend = Arc::new(MemoryBackend::default());
        let test_data_dir = crate::persistence::test_data_dir();
        let data_dir = test_data_dir.path().to_path_buf();
        let object_store = Arc::new(EncryptedObjectStore::new(
            object_backend.clone(),
            EncryptionKey::new("test", [7_u8; 32]).unwrap(),
        ));
        let mut storage = Self::new(StorageRuntimeParts {
            data_dir,
            object_store,
            runtime_budgets: RuntimeBudgets::from_config(Default::default()),
            cursor_signing_key: Arc::from(b"scope-test-cursor-signing-key".as_slice()),
            native_vcs: NativeVcsRuntime::new(
                &[7_u8; 32],
                object_backend.clone(),
                NativeHistoryWindow::default(),
            ),
            media: MediaRuntime::for_tests(),
        });
        storage.test_object_backend = object_backend;
        storage.test_data_dir = Some(test_data_dir);
        storage
    }

    fn new(parts: StorageRuntimeParts) -> Self {
        let StorageRuntimeParts {
            data_dir,
            object_store,
            runtime_budgets,
            cursor_signing_key,
            native_vcs,
            media,
        } = parts;
        let runtime_budgets = Arc::new(runtime_budgets);
        let object_store = Arc::new(BudgetedObjectStore::new(
            object_store,
            runtime_budgets.clone(),
        ));
        Self {
            data_dir: Arc::new(data_dir),
            object_store,
            runtime_budgets,
            cursor_signing_key,
            native_vcs,
            media,
            #[cfg(test)]
            test_object_backend: Arc::new(scope_storage::MemoryBackend::default()),
            #[cfg(test)]
            test_data_dir: None,
        }
    }
}

struct StorageRuntimeParts {
    data_dir: PathBuf,
    object_store: Arc<dyn ObjectStore>,
    runtime_budgets: RuntimeBudgets,
    cursor_signing_key: Arc<[u8]>,
    native_vcs: NativeVcsRuntime,
    media: MediaRuntime,
}

const STALE_GIT_DIRS: [&str; 4] = ["git-cache", "git-rx", "git-segments", "git-jobs"];

fn discard_stale_git_dirs(data_dir: &std::path::Path) {
    for name in STALE_GIT_DIRS {
        let path = data_dir.join(name);
        if let Err(error) = std::fs::remove_dir_all(&path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%error, path = %path.display(), "failed to remove a stale Git directory");
        }
    }
}

const CURSOR_KEY_DERIVATION_CONTEXT: &[u8] = b"scope.push-intent.signing-key.v1";

fn cursor_signing_key(shared_root_key: &[u8]) -> anyhow::Result<Arc<[u8]>> {
    use hmac::{KeyInit as _, Mac as _};
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(shared_root_key)?;
    mac.update(CURSOR_KEY_DERIVATION_CONTEXT);
    Ok(Arc::from(mac.finalize().into_bytes().to_vec()))
}
