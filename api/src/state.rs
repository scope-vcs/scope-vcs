use crate::storage_runtime::{StorageRuntime, StorageSource};
use crate::{
    auth::{cache::AuthCache, clerk::ClerkVerifier, cli::CliAuthService},
    background_work::BackgroundWakeups,
    clerk_backend::ClerkBackend,
    config::RuntimeRole,
    config::{git_public_url_from_env, metadata_pool_config_from_env},
    dependency_analysis::DependencyCache,
    github::GitHubApp,
    invite_mailer::InviteMailer,
    media_grants::MediaTokenSigner,
    repo_events::RepoChangeBus,
    runtime_budgets::RuntimeBudgets,
};
use scope_media_storage::MediaStorage;
use scope_postgres::db::{MetadataStore, RepoChangeListener};
use scope_product_analytics::{EventSource, ProductAnalytics};
use std::{path::PathBuf, sync::Arc};
use tokio::sync::Semaphore;

#[derive(Clone)]
pub struct AppState(Arc<SharedState>);

impl std::ops::Deref for AppState {
    type Target = SharedState;

    fn deref(&self) -> &SharedState {
        &self.0
    }
}

#[cfg(test)]
impl std::ops::DerefMut for AppState {
    fn deref_mut(&mut self) -> &mut SharedState {
        Arc::make_mut(&mut self.0)
    }
}

#[cfg_attr(test, derive(Clone))]
pub struct SharedState {
    pub(crate) runtime_role: RuntimeRole,
    pub(crate) wakeups: Arc<BackgroundWakeups>,
    pub(crate) check_refreshes: Arc<crate::use_cases::request_checks::CheckRefreshes>,
    pub(crate) opened_log_turns: Arc<crate::http::request_limits::OpenedLogTurns>,
    pub(crate) check_confirmations: Arc<crate::use_cases::request_checks::CheckRefreshes>,
    pub(crate) clerk_backend: ClerkBackend,
    pub(crate) github: Option<Arc<GitHubApp>>,
    pub(crate) invite_mailer: InviteMailer,
    pub(crate) metadata: MetadataStore,
    pub(crate) data_dir: Arc<PathBuf>,
    pub(crate) clerk: ClerkVerifier,
    pub(crate) auth_cache: AuthCache,
    pub(crate) media_storage: MediaStorage,
    pub(crate) media_tokens: MediaTokenSigner,
    pub(crate) media_upload_slots: Arc<Semaphore>,
    pub(crate) media_read_slots: Arc<Semaphore>,
    pub(crate) runtime_budgets: Arc<RuntimeBudgets>,
    pub(crate) product_analytics: ProductAnalytics,
    pub(crate) repo_events: RepoChangeBus,
    pub(crate) repo_change_listener: Option<Arc<RepoChangeListener>>,
    pub(crate) cursor_signing_key: Arc<[u8]>,
    pub(crate) git_public_url: Arc<str>,
    pub(crate) dependency_cache: Arc<DependencyCache>,
    pub(crate) main_checks: Arc<crate::http::request_state::MainChecks>,
    pub(crate) slab_reads: Arc<crate::vcs::SlabReads>,
    pub(crate) blob_packs: Arc<crate::vcs::BlobPacks>,
    pub(crate) main_trees: Arc<crate::vcs::MainTrees>,
    pub(crate) request_tips: Arc<crate::vcs::TipIndex>,
    pub(crate) view_files: Arc<crate::vcs::ViewFiles>,
    pub(crate) native_rollout: Arc<crate::native_rollout::NativeRollout>,
    pub(crate) native_vcs_history: crate::config::NativeHistoryWindow,
    pub(crate) vcs_master_keys: Arc<scope_vcs::MasterKeyRing>,
    pub(crate) rotate_inline: bool,
    pub(crate) object_backend: Arc<dyn scope_storage::ObjectBackend>,
    #[cfg(test)]
    pub(crate) test_object_backend: Arc<scope_storage::MemoryBackend>,
    #[cfg(test)]
    pub(crate) _test_data_dir: Option<Arc<tempfile::TempDir>>,
}

pub(crate) struct AppServices {
    pub(crate) storage: StorageRuntime,
    pub(crate) metadata: MetadataStore,
    pub(crate) product_analytics: ProductAnalytics,
    pub(crate) git_public_url: String,
}

struct Integrations {
    clerk: ClerkVerifier,
    clerk_backend: ClerkBackend,
    github: Option<Arc<GitHubApp>>,
    invite_mailer: InviteMailer,
}

impl Integrations {
    fn from_env() -> anyhow::Result<Self> {
        Ok(Self {
            clerk: ClerkVerifier::from_env(),
            clerk_backend: ClerkBackend::from_env(),
            github: GitHubApp::from_env()?.map(Arc::new),
            invite_mailer: InviteMailer::from_env(),
        })
    }

    #[cfg(test)]
    fn for_tests() -> Self {
        Self {
            clerk: ClerkVerifier::new_with_policy(
                Some("https://clerk.test".to_string()),
                Some("http://127.0.0.1/.well-known/jwks.json".to_string()),
                crate::auth::clerk::ClerkTokenPolicy {
                    authorized_parties: vec![crate::config::LOCAL_APP_ORIGIN.to_string()],
                    audiences: vec![crate::config::DEFAULT_CLERK_AUDIENCE.to_string()],
                },
            ),
            clerk_backend: ClerkBackend::Scripted(Default::default()),
            github: None,
            invite_mailer: InviteMailer::Recording(Default::default()),
        }
    }
}

impl AppState {
    pub async fn from_env(runtime_role: RuntimeRole) -> anyhow::Result<Self> {
        let git_public_url = git_public_url_from_env(None)?;
        let storage = StorageRuntime::from_env(StorageSource::S3)?;
        let metadata = MetadataStore::connect_with_config(metadata_pool_config_from_env()?).await?;
        Self::connect(
            AppServices {
                storage,
                metadata,
                product_analytics: ProductAnalytics::from_env(EventSource::Api)?,
                git_public_url,
            },
            runtime_role,
        )
        .await
    }

    pub(crate) async fn connect(
        services: AppServices,
        runtime_role: RuntimeRole,
    ) -> anyhow::Result<Self> {
        let integrations = Integrations::from_env()?;
        let repo_events = RepoChangeBus::default();
        let repo_change_listener = if runtime_role.serves_api() {
            let listener_bus = repo_events.clone();
            let lost_bus = repo_events.clone();
            let listener = services
                .metadata
                .repositories()
                .listen_for_repo_changes(
                    move |payload| listener_bus.publish_notification_payload(&payload),
                    move || lost_bus.notifications_lost(),
                )
                .await?;
            repo_events.notifications_lost();
            Some(Arc::new(listener))
        } else {
            None
        };
        Ok(Self::assemble(
            services,
            integrations,
            repo_events,
            repo_change_listener,
            runtime_role,
        ))
    }

    fn assemble(
        services: AppServices,
        integrations: Integrations,
        repo_events: RepoChangeBus,
        repo_change_listener: Option<Arc<RepoChangeListener>>,
        runtime_role: RuntimeRole,
    ) -> Self {
        let AppServices {
            storage,
            metadata,
            product_analytics,
            git_public_url,
        } = services;
        Self(Arc::new(SharedState {
            runtime_role,
            wakeups: Arc::default(),
            check_refreshes: Arc::default(),
            opened_log_turns: Arc::default(),
            check_confirmations: Arc::default(),
            clerk_backend: integrations.clerk_backend,
            github: integrations.github,
            invite_mailer: integrations.invite_mailer,
            metadata,
            data_dir: storage.data_dir,
            clerk: integrations.clerk,
            auth_cache: AuthCache::default(),
            media_storage: storage.media.storage,
            media_tokens: storage.media.tokens,
            media_upload_slots: storage.media.upload_slots,
            media_read_slots: storage.media.read_slots,
            runtime_budgets: storage.runtime_budgets,
            product_analytics,
            repo_events,
            repo_change_listener,
            cursor_signing_key: storage.cursor_signing_key,
            git_public_url: Arc::from(git_public_url),
            dependency_cache: Arc::default(),
            main_checks: Arc::default(),
            slab_reads: Arc::new(crate::vcs::SlabReads::new(
                storage.native_vcs.slab_range_reads,
            )),
            blob_packs: Arc::new(crate::vcs::BlobPacks::new(
                storage.native_vcs.git_blob_pack_bytes,
            )),
            main_trees: Arc::default(),
            request_tips: Arc::default(),
            view_files: Arc::default(),
            native_rollout: storage.native_vcs.rollout,
            native_vcs_history: storage.native_vcs.history_window,
            vcs_master_keys: storage.native_vcs.master_keys,
            rotate_inline: storage.native_vcs.rotate_inline,
            object_backend: storage.native_vcs.object_backend,
            #[cfg(test)]
            test_object_backend: storage.test_object_backend,
            #[cfg(test)]
            _test_data_dir: storage.test_data_dir,
        }))
    }

    pub(crate) fn cli_auth(&self) -> CliAuthService {
        CliAuthService::new(self.metadata.auth(), self.auth_cache.clone())
    }

    pub fn end_event_streams(&self) {
        self.repo_events.close();
    }

    pub async fn shutdown(&self) {
        if let Some(listener) = &self.repo_change_listener {
            listener.shutdown().await;
        }
        self.product_analytics.shutdown().await;
    }

    #[cfg(test)]
    pub(crate) fn test_state() -> Self {
        install_test_tracing();
        let target = scope_postgres::db::TestDatabaseTarget::required().unwrap();
        Self::assemble(
            AppServices {
                storage: StorageRuntime::for_tests(),
                metadata: MetadataStore::connect_fresh_for_tests(&target).unwrap(),
                product_analytics: ProductAnalytics::disabled(),
                git_public_url: crate::config::LOCAL_API_ORIGIN.to_string(),
            },
            Integrations::for_tests(),
            RepoChangeBus::default(),
            None,
            RuntimeRole::All,
        )
    }

    #[cfg(test)]
    pub(crate) fn replica_for_tests(&self) -> Self {
        let test_data_dir = crate::persistence::test_data_dir();
        let data_dir = test_data_dir.path().to_path_buf();
        Self(Arc::new(SharedState {
            wakeups: Arc::default(),
            check_refreshes: Arc::default(),
            opened_log_turns: Arc::default(),
            check_confirmations: Arc::default(),
            auth_cache: AuthCache::default(),
            repo_events: RepoChangeBus::default(),
            dependency_cache: Arc::default(),
            main_checks: Arc::default(),
            slab_reads: Arc::new(crate::vcs::SlabReads::new(false)),
            blob_packs: Arc::new(crate::vcs::BlobPacks::new(u64::MAX)),
            main_trees: Arc::default(),
            request_tips: Arc::default(),
            view_files: Arc::default(),
            data_dir: Arc::new(data_dir),
            _test_data_dir: Some(test_data_dir),
            ..SharedState::clone(self)
        }))
    }
}

#[cfg(test)]
fn install_test_tracing() {
    static INSTALL: std::sync::Once = std::sync::Once::new();
    INSTALL.call_once(|| {
        let filter = tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| "error".into());
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .with_test_writer()
            .init();
    });
}

#[cfg(test)]
mod tests {
    use super::AppState;
    use std::sync::Arc;

    #[tokio::test]
    async fn copies_share_one_handle_until_one_is_changed() {
        let state = AppState::test_state();
        let holders = Arc::strong_count(&state.wakeups);
        let mut changed = state.clone();
        assert_eq!(Arc::strong_count(&state.wakeups), holders);

        changed.wakeups = Arc::default();
        assert!(!Arc::ptr_eq(&state.wakeups, &changed.wakeups));
    }
}
