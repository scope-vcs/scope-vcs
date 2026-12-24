use super::MetadataStore;
use crate::error::PostgresError;
use sea_orm::{
    AccessMode, DatabaseConnection, DatabaseTransaction, IsolationLevel, SqlxPostgresConnector,
    TransactionTrait,
};
use sqlx::{
    Connection,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{sync::Arc, time::Duration};

pub const DEFAULT_METADATA_POOL_MAX_CONNECTIONS: u32 = 24;
pub(super) const PING_AFTER_IDLE: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct MetadataPoolConfig {
    pub database_url: String,
    pub direct_database_url: Option<String>,
    pub max_connections: u32,
    pub statement_cache_capacity: Option<usize>,
}

impl MetadataPoolConfig {
    pub fn new(database_url: String) -> Self {
        Self {
            database_url,
            direct_database_url: None,
            max_connections: DEFAULT_METADATA_POOL_MAX_CONNECTIONS,
            statement_cache_capacity: None,
        }
    }

    fn pooled_through_pgbouncer(&self) -> bool {
        self.direct_database_url.is_some()
    }

    pub(super) fn session_options(&self, options: PgConnectOptions) -> PgConnectOptions {
        let options = match self.statement_cache_capacity {
            Some(capacity) => options.statement_cache_capacity(capacity),
            None => options,
        };
        if self.pooled_through_pgbouncer() {
            options
        } else {
            options.options([("jit", "off")])
        }
    }
}

pub(super) async fn connect_postgres_store(
    config: MetadataPoolConfig,
) -> anyhow::Result<MetadataStore> {
    let options = config.database_url.parse()?;
    connect_postgres_store_with_options(config, options).await
}

pub(super) async fn connect_postgres_store_with_options(
    config: MetadataPoolConfig,
    connection_options: PgConnectOptions,
) -> anyhow::Result<MetadataStore> {
    if config.statement_cache_capacity == Some(0) {
        anyhow::bail!(
            "metadata statement cache capacity must be positive; PgBouncer transaction pooling requires named prepared statements"
        );
    }
    let db = connect_writer_database(
        config.session_options(connection_options),
        config.max_connections,
        PING_AFTER_IDLE,
    )
    .await?;
    if let Err(error) = crate::migrations::assert_runnable_state(&db).await {
        db.close().await?;
        return Err(error.into());
    }
    Ok(MetadataStore {
        db: Arc::new(db),
        direct_database_url: Some(Arc::from(
            config.direct_database_url.unwrap_or(config.database_url),
        )),
        notifiers: Default::default(),
        #[cfg(any(test, feature = "test-support"))]
        _test_schema: None,
    })
}

pub(super) async fn connect_writer_database(
    connection_options: PgConnectOptions,
    max_connections: u32,
    ping_after_idle: Duration,
) -> anyhow::Result<DatabaseConnection> {
    let pool = PgPoolOptions::new()
        .min_connections(1)
        .max_connections(max_connections)
        .test_before_acquire(false)
        .before_acquire(move |connection, meta| {
            Box::pin(async move {
                if meta.idle_for >= ping_after_idle {
                    connection.ping().await?;
                }
                Ok(true)
            })
        })
        .connect_with(connection_options)
        .await?;
    Ok(SqlxPostgresConnector::from_sqlx_postgres_pool(pool))
}

pub(super) fn session_database_url(
    direct_database_url: Option<&Arc<str>>,
    purpose: &str,
) -> Result<Arc<str>, PostgresError> {
    direct_database_url.cloned().ok_or_else(|| {
        PostgresError::internal_message(format!("{purpose} requires a PostgreSQL URL"))
    })
}

#[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "begin_metadata_read_snapshot"))]
pub(super) async fn begin_metadata_read_snapshot(
    db: &DatabaseConnection,
) -> Result<DatabaseTransaction, PostgresError> {
    db.begin_with_config(
        Some(IsolationLevel::RepeatableRead),
        Some(AccessMode::ReadOnly),
    )
    .await
    .map_err(PostgresError::from)
}
