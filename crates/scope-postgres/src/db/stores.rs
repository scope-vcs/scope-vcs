#[cfg(feature = "local-dev")]
use super::connection::connect_postgres_store_with_options;
use super::connection::{MetadataPoolConfig, connect_postgres_store};
#[cfg(any(test, feature = "test-support"))]
use super::test_support::{self, TestDatabaseTarget};
use super::{
    ContentRefFence, content_fences,
    merge_turns::MergeTurnReleases,
    repo_change_notifications::{MetadataNotifiers, QueuedNotifier},
};
use crate::error::PostgresError;
use scope_domain::content_ref::ContentRef;
use sea_orm::DatabaseConnection;
use std::sync::Arc;

#[derive(Clone)]
pub struct MetadataStore {
    pub(super) db: Arc<DatabaseConnection>,
    pub(super) read_db: Arc<DatabaseConnection>,
    pub(super) direct_database_url: Option<Arc<str>>,
    pub(super) notifiers: MetadataNotifiers,
    pub(super) merge_turn_releases: MergeTurnReleases,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) _test_schema: Option<Arc<test_support::TestSchemaLease>>,
}

#[derive(Clone)]
pub struct JobStore {
    pub(super) db: Arc<DatabaseConnection>,
    pub(super) direct_database_url: Option<Arc<str>>,
    pub(super) worker_wakeup_notifier: QueuedNotifier,
}

#[derive(Clone)]
pub struct AdminStore {
    pub(super) db: Arc<DatabaseConnection>,
    pub(super) read_db: Arc<DatabaseConnection>,
}

#[derive(Clone)]
pub struct AuthStore {
    pub(super) db: Arc<DatabaseConnection>,
    pub(super) direct_database_url: Option<Arc<str>>,
}

#[derive(Clone)]
pub struct CleanupStore {
    pub(super) db: Arc<DatabaseConnection>,
}

#[derive(Clone)]
pub struct RepositoryStore {
    pub(super) db: Arc<DatabaseConnection>,
    pub(super) read_db: Arc<DatabaseConnection>,
    pub(super) direct_database_url: Option<Arc<str>>,
    pub(super) repo_change_notifier: QueuedNotifier,
    pub(super) merge_turn_releases: MergeTurnReleases,
}

#[derive(Clone)]
pub struct RequestStore {
    pub(super) db: Arc<DatabaseConnection>,
    pub(super) read_db: Arc<DatabaseConnection>,
}

#[derive(Clone)]
pub struct MediaStore {
    pub(super) db: Arc<DatabaseConnection>,
}

impl MetadataStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "acquire_content_ref_fence"))]
    pub async fn acquire_content_ref_fence(
        &self,
        content_refs: &[ContentRef],
    ) -> Result<ContentRefFence, PostgresError> {
        content_fences::acquire_content_ref_fence(
            self.db.as_ref(),
            self.direct_database_url.as_ref(),
            content_refs,
        )
        .await
    }

    pub fn admin(&self) -> AdminStore {
        AdminStore {
            db: Arc::clone(&self.db),
            read_db: Arc::clone(&self.read_db),
        }
    }

    pub fn auth(&self) -> AuthStore {
        AuthStore {
            db: Arc::clone(&self.db),
            direct_database_url: self.direct_database_url.clone(),
        }
    }

    pub fn cleanup(&self) -> CleanupStore {
        CleanupStore {
            db: Arc::clone(&self.db),
        }
    }

    pub fn repositories(&self) -> RepositoryStore {
        RepositoryStore {
            db: Arc::clone(&self.db),
            read_db: Arc::clone(&self.read_db),
            direct_database_url: self.direct_database_url.clone(),
            repo_change_notifier: self.notifiers.repo_changes.clone(),
            merge_turn_releases: self.merge_turn_releases.clone(),
        }
    }

    pub fn requests(&self) -> RequestStore {
        RequestStore {
            db: Arc::clone(&self.db),
            read_db: Arc::clone(&self.read_db),
        }
    }

    pub fn media(&self) -> MediaStore {
        MediaStore {
            db: Arc::clone(&self.db),
        }
    }

    pub fn jobs(&self) -> JobStore {
        JobStore {
            db: Arc::clone(&self.db),
            direct_database_url: self.direct_database_url.clone(),
            worker_wakeup_notifier: self.notifiers.worker_wakeups.clone(),
        }
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "connect"))]
    pub async fn connect(database_url: String) -> anyhow::Result<Self> {
        connect_postgres_store(MetadataPoolConfig::new(database_url)).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "connect"))]
    pub async fn connect_with_config(config: MetadataPoolConfig) -> anyhow::Result<Self> {
        connect_postgres_store(config).await
    }

    #[cfg(feature = "local-dev")]
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "connect_local_dev"))]
    pub async fn connect_local_dev(
        target: crate::local_dev_database::LocalDevDatabase,
    ) -> anyhow::Result<Self> {
        connect_postgres_store_with_options(MetadataPoolConfig::new(target.url), target.options)
            .await
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn connect_fresh_for_tests(target: &TestDatabaseTarget) -> anyhow::Result<Self> {
        test_support::connect_postgres_test_store(target)
    }
}
