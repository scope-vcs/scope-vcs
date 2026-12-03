use super::MetadataStore;
use crate::error::PostgresError;
use sea_orm::{
    AccessMode, ConnectOptions, DatabaseConnection, DatabaseTransaction, IsolationLevel,
    SqlxPostgresConnector, TransactionTrait,
};
use sqlx::postgres::PgConnectOptions;
use std::sync::Arc;

pub const DEFAULT_METADATA_POOL_MAX_CONNECTIONS: u32 = 24;

#[derive(Clone)]
pub struct MetadataPoolConfig {
    pub database_url: String,
    pub direct_database_url: Option<String>,
    pub read_database_url: Option<String>,
    pub max_connections: u32,
    pub read_max_connections: u32,
    pub statement_cache_capacity: Option<usize>,
}

impl MetadataPoolConfig {
    pub fn new(database_url: String) -> Self {
        Self {
            database_url,
            direct_database_url: None,
            read_database_url: None,
            max_connections: DEFAULT_METADATA_POOL_MAX_CONNECTIONS,
            read_max_connections: DEFAULT_METADATA_POOL_MAX_CONNECTIONS,
            statement_cache_capacity: None,
        }
    }

    pub fn without_read_replica(mut self) -> Self {
        self.read_database_url = None;
        self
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
        &config.database_url,
        config.session_options(connection_options),
        config.max_connections,
    )
    .await?;
    if let Err(error) = crate::migrations::assert_exact_state(&db).await {
        db.close().await?;
        return Err(error.into());
    }
    let read_db = match config
        .read_database_url
        .as_deref()
        .filter(|url| *url != config.database_url)
    {
        Some(read_url) => match connect_read_replica(&config, read_url).await {
            Ok(read_db) => Some(read_db),
            Err(error) => {
                db.close().await?;
                return Err(error);
            }
        },
        None => None,
    };
    let db = Arc::new(db);
    let read_db = read_db.map_or_else(|| Arc::clone(&db), Arc::new);
    Ok(MetadataStore {
        db,
        read_db,
        merge_turn_releases: Default::default(),
        direct_database_url: Some(Arc::from(
            config.direct_database_url.unwrap_or(config.database_url),
        )),
        notifiers: Default::default(),
        #[cfg(any(test, feature = "test-support"))]
        _test_schema: None,
    })
}

async fn connect_read_replica(
    config: &MetadataPoolConfig,
    read_url: &str,
) -> anyhow::Result<DatabaseConnection> {
    let read_db = connect_writer_database(
        read_url,
        config.session_options(read_url.parse()?),
        config.read_max_connections,
    )
    .await?;
    if let Err(error) = crate::migrations::assert_exact_state(&read_db).await {
        read_db.close().await?;
        return Err(error.into());
    }
    Ok(read_db)
}

pub(super) async fn connect_writer_database(
    database_url: &str,
    connection_options: PgConnectOptions,
    max_connections: u32,
) -> anyhow::Result<DatabaseConnection> {
    let mut options = ConnectOptions::new(database_url.to_string());
    options.min_connections(1);
    options.max_connections(max_connections);
    let pool = options
        .sqlx_pool_options()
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
    .map_err(PostgresError::internal)
}
