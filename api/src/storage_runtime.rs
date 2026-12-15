#[cfg(feature = "local-dev")]
use crate::config::non_empty_env;
use crate::{
    config::{
        NativeHistoryWindow, SCOPE_OBJECT_ENCRYPTION_KEY_ENV, data_dir, git_repo_root,
        native_vcs_history_window_from_env,
    },
    media_grants::MediaTokenSigner,
    persistence::ensure_private_dir,
    runtime_budgets::RuntimeBudgets,
};
use scope_media_storage::{MediaStorage, MediaStorageSettings};
use scope_service_runtime::env;
#[cfg(feature = "local-dev")]
use scope_storage::FileBackend;
use scope_storage::{ObjectBackend, S3Backend, S3Settings};
use scope_vcs::{MasterKey, MasterKeyRing};
#[cfg(feature = "local-dev")]
use std::path::Path;
use std::{path::PathBuf, sync::Arc};
use tokio::sync::Semaphore;

const NATIVE_KEYS: &str = "SCOPE_NATIVE_VCS_KEYS";
const NATIVE_ACTIVE_KEY_VERSION: &str = "SCOPE_NATIVE_VCS_ACTIVE_KEY_VERSION";
const SLAB_RANGE_READS: &str = "SCOPE_NATIVE_VCS_SLAB_RANGE_READS";
const ROTATE_INLINE: &str = "SCOPE_NATIVE_VCS_ROTATE_INLINE";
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
    pub(crate) rollout: Arc<crate::native_rollout::NativeRollout>,
    pub(crate) master_keys: Arc<MasterKeyRing>,
    pub(crate) rotate_inline: bool,
    pub(crate) slab_range_reads: crate::vcs::SlabRangeReadPolicy,
    pub(crate) object_backend: Arc<dyn ObjectBackend>,
    pub(crate) history_window: NativeHistoryWindow,
}

pub(crate) fn slab_range_read_policy(
    lookup: impl Fn(&str) -> anyhow::Result<Option<String>>,
) -> anyhow::Result<crate::vcs::SlabRangeReadPolicy> {
    Ok(crate::vcs::SlabRangeReadPolicy::from_env_value(env::parse(
        lookup,
        SLAB_RANGE_READS,
    )?))
}

pub fn native_vcs_key_ring_from_env(root: &[u8; 32]) -> anyhow::Result<MasterKeyRing> {
    native_vcs_key_ring(root, env::var)
}

pub(crate) fn native_vcs_key_ring(
    root: &[u8; 32],
    lookup: impl Fn(&str) -> anyhow::Result<Option<String>>,
) -> anyhow::Result<MasterKeyRing> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct NativeKey {
        version: u32,
        key: String,
    }

    let active = env::parse(&lookup, NATIVE_ACTIVE_KEY_VERSION)?.unwrap_or(1);
    let mut keys = vec![MasterKey::derive_from_root(root, 1)];
    if let Some(configured) = lookup(NATIVE_KEYS)? {
        let extra: Vec<NativeKey> = serde_json::from_str(&configured).map_err(|_| {
            anyhow::anyhow!("{NATIVE_KEYS} must be a JSON array of version and key pairs")
        })?;
        for entry in extra {
            let raw: [u8; 32] = STANDARD
                .decode(entry.key)
                .ok()
                .and_then(|bytes| bytes.try_into().ok())
                .ok_or_else(|| {
                    anyhow::anyhow!("{NATIVE_KEYS} requires base64-encoded 32-byte keys")
                })?;
            anyhow::ensure!(
                &raw != root,
                "{NATIVE_KEYS} must use independent native keys"
            );
            keys.push(MasterKey::derive_from_root(&raw, entry.version));
        }
    }
    Ok(MasterKeyRing::new(active, keys)?)
}

pub(crate) enum StorageSource {
    S3,
    #[cfg(feature = "local-dev")]
    Filesystem,
}

pub(crate) struct StorageRuntime {
    pub(crate) data_dir: Arc<PathBuf>,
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
        let backend: Arc<dyn ObjectBackend> = match source {
            StorageSource::S3 => s3_backend_from_env()?,
            #[cfg(feature = "local-dev")]
            StorageSource::Filesystem => file_backend_from_env(&data_dir.join("objects"))?,
        };
        discard_stale_git_dirs(&data_dir);
        let history_window = native_vcs_history_window_from_env()
            .map_err(|error| anyhow::anyhow!("native VCS history retention is invalid: {error}"))?;
        let native_vcs = NativeVcsRuntime {
            rollout: Arc::new(crate::native_rollout::NativeRollout::from_env()?),
            master_keys: Arc::new(native_vcs_key_ring_from_env(&raw_key)?),
            slab_range_reads: slab_range_read_policy(env::var)?,
            rotate_inline: env::parse(env::var, ROTATE_INLINE)?.unwrap_or(false),
            object_backend: backend,
            history_window,
        };
        native_vcs.rollout.record(
            &native_vcs.master_keys,
            history_window,
            native_vcs.rotate_inline,
        )?;
        let media = MediaRuntime::from_env(&source, &data_dir, &raw_key)?;
        Ok(Self::new(StorageRuntimeParts {
            data_dir,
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
        let mut storage = Self::new(StorageRuntimeParts {
            data_dir,
            runtime_budgets: RuntimeBudgets::from_config(Default::default()),
            cursor_signing_key: Arc::from(b"scope-test-cursor-signing-key".as_slice()),
            native_vcs: NativeVcsRuntime {
                rollout: Arc::default(),
                master_keys: Arc::new(native_vcs_key_ring(&[7; 32], |_| Ok(None)).unwrap()),
                rotate_inline: false,
                slab_range_reads: crate::vcs::SlabRangeReadPolicy::Enabled,
                object_backend: object_backend.clone(),
                history_window: NativeHistoryWindow::default(),
            },
            media: MediaRuntime::for_tests(),
        });
        storage.test_object_backend = object_backend;
        storage.test_data_dir = Some(test_data_dir);
        storage
    }

    fn new(parts: StorageRuntimeParts) -> Self {
        let StorageRuntimeParts {
            data_dir,
            runtime_budgets,
            cursor_signing_key,
            native_vcs,
            media,
        } = parts;
        Self {
            data_dir: Arc::new(data_dir),
            runtime_budgets: Arc::new(runtime_budgets),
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

#[cfg(feature = "local-dev")]
const SCOPE_OBJECT_STORE_DIR_ENV: &str = "SCOPE_OBJECT_STORE_DIR";

pub(crate) fn encryption_key_from_env() -> anyhow::Result<[u8; 32]> {
    scope_storage::config::encryption_key_from_env(SCOPE_OBJECT_ENCRYPTION_KEY_ENV)
        .map_err(anyhow::Error::from)
}

pub(crate) fn s3_settings_from_env() -> anyhow::Result<S3Settings> {
    S3Settings::from_env("SCOPE_BUCKET").map_err(anyhow::Error::from)
}

pub(crate) fn s3_backend_from_env() -> anyhow::Result<Arc<dyn ObjectBackend>> {
    Ok(Arc::new(S3Backend::new(s3_settings_from_env()?)?))
}

#[cfg(feature = "local-dev")]
pub(crate) fn file_backend_from_env(default_root: &Path) -> anyhow::Result<Arc<dyn ObjectBackend>> {
    let root = non_empty_env(SCOPE_OBJECT_STORE_DIR_ENV)
        .map(PathBuf::from)
        .unwrap_or_else(|| default_root.to_path_buf());
    Ok(Arc::new(FileBackend::new(root)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    #[test]
    fn native_key_configuration_rejects_ambiguous_or_unreadable_writers_without_logging_keys() {
        let raw = STANDARD.encode([19_u8; 32]);
        let entry = format!(r#"{{"version":2,"key":"{raw}"}}"#);
        for configured in [
            "[]".to_string(),
            format!("[{entry},{entry}]"),
            format!(r#"[{entry},{{"version":1,"key":"{raw}"}}]"#),
            format!(r#"[{entry},{{"version":32768,"key":"{raw}"}}]"#),
            format!(r#"[{{"version":2,"key":"{raw}!"}}]"#),
            format!(r#"[{{"version":2,"{raw}":"invalid"}}]"#),
        ] {
            let lookup = [
                (NATIVE_KEYS, configured.as_str()),
                (NATIVE_ACTIVE_KEY_VERSION, "2"),
            ];
            let result = native_vcs_key_ring(&[7; 32], env::fixed(&lookup));
            let Err(error) = result else {
                panic!("invalid key configuration was accepted")
            };
            assert!(!format!("{error:?}").contains(&raw));
        }
    }

    #[test]
    fn slab_range_read_policy_defaults_to_web_and_respects_explicit_override() {
        use crate::vcs::SlabRangeReadPolicy;

        assert_eq!(
            slab_range_read_policy(env::fixed(&[])).unwrap(),
            SlabRangeReadPolicy::WebDefault
        );
        assert_eq!(
            slab_range_read_policy(env::fixed(&[(SLAB_RANGE_READS, "   ")])).unwrap(),
            SlabRangeReadPolicy::WebDefault
        );
        assert_eq!(
            slab_range_read_policy(env::fixed(&[(SLAB_RANGE_READS, "true")])).unwrap(),
            SlabRangeReadPolicy::Enabled
        );
        assert_eq!(
            slab_range_read_policy(env::fixed(&[(SLAB_RANGE_READS, "false")])).unwrap(),
            SlabRangeReadPolicy::Disabled
        );
        assert!(slab_range_read_policy(env::fixed(&[(SLAB_RANGE_READS, "yes")])).is_err());
    }
}
