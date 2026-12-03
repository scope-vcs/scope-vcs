use super::*;
use crate::{
    db::{
        MetadataPoolConfig, apply_maintenance_migrations, connect_postgres_store,
        connect_writer_database,
    },
    error::PostgresError,
};

#[tokio::test]
async fn ordinary_startup_refuses_pending_maintenance_migration() {
    let (target, db, _lease) = isolated_database().await;

    let error = migrations::assert_exact_state(db.as_ref())
        .await
        .unwrap_err();

    assert!(error.to_string().contains("have not been applied"));
    let plan = migrations::plan(db.as_ref()).await.unwrap();
    assert_eq!(
        plan.pending[0].name,
        migrations::Migrator::migrations()[0].name()
    );
    assert!(plan.applied.is_empty());

    let api_error =
        match connect_postgres_store(MetadataPoolConfig::new(target.schema_database_url())).await {
            Ok(_) => panic!("API must refuse a pending maintenance migration"),
            Err(error) => error,
        };
    assert!(api_error.to_string().contains("have not been applied"));
    assert_eq!(migrations::plan(db.as_ref()).await.unwrap(), plan);
}

#[tokio::test]
async fn direct_sessions_disable_jit_while_pgbouncer_sessions_keep_named_statements() {
    let (target, _db, _lease) = isolated_database().await;
    let database_url = target.schema_database_url();
    let direct = MetadataPoolConfig::new(database_url.clone());
    let pgbouncer = MetadataPoolConfig {
        direct_database_url: Some(database_url.clone()),
        statement_cache_capacity: Some(16),
        ..direct.clone()
    };
    for (config, jit_off) in [(direct, true), (pgbouncer, false)] {
        let writer = connect_writer_database(
            &database_url,
            config.session_options(database_url.parse().unwrap()),
            1,
        )
        .await
        .unwrap();
        let row = writer
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Postgres,
                "SELECT (SELECT source = 'client' AND setting = 'off' FROM pg_settings WHERE name = 'jit') AS jit_off,
                        EXISTS (SELECT 1 FROM pg_prepared_statements) AS prepared"
                    .to_string(),
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<bool>("", "jit_off").unwrap(), jit_off);
        assert!(row.try_get::<bool>("", "prepared").unwrap());
    }
}

#[tokio::test]
async fn maintenance_migrations_apply_while_a_writer_stays_connected() {
    let (target, db, _lease) = isolated_database().await;
    let database_url = target.schema_database_url();
    let writer = connect_writer_database(
        &database_url,
        database_url.parse().unwrap(),
        crate::db::connection::DEFAULT_METADATA_POOL_MAX_CONNECTIONS,
    )
    .await
    .unwrap();

    apply_maintenance_migrations(database_url, Default::default())
        .await
        .unwrap();
    migrations::assert_exact_state(db.as_ref()).await.unwrap();
    assert!(migrations::plan(db.as_ref()).await.unwrap().exact);
    writer.ping().await.unwrap();
    writer.close().await.unwrap();

    let worker_store =
        connect_postgres_store(MetadataPoolConfig::new(target.schema_database_url()))
            .await
            .unwrap();
    worker_store.admin().readiness_check().await.unwrap();

    let database_url = target.schema_database_url();
    let pooled_config = MetadataPoolConfig {
        direct_database_url: Some(format!("{database_url}&application_name=scope-direct")),
        read_database_url: Some(format!("{database_url}&application_name=scope-read")),
        read_max_connections: 1,
        statement_cache_capacity: Some(16),
        ..MetadataPoolConfig::new(database_url)
    };
    let uncached = connect_postgres_store(MetadataPoolConfig {
        statement_cache_capacity: Some(0),
        ..pooled_config.clone()
    })
    .await
    .err()
    .unwrap();
    assert!(uncached.to_string().contains("statement cache capacity"));
    let (unmigrated_replica, _replica_db, _replica_lease) = isolated_database().await;
    let stale_replica = connect_postgres_store(MetadataPoolConfig {
        read_database_url: Some(unmigrated_replica.schema_database_url()),
        ..pooled_config.clone()
    })
    .await
    .err()
    .unwrap();
    assert!(stale_replica.to_string().contains("have not been applied"));

    let pooled_store = connect_postgres_store(pooled_config).await.unwrap();
    pooled_store.admin().readiness_check().await.unwrap();
    let repositories = pooled_store.repositories();
    assert!(
        repositories
            .github_workflow_names("nobody/missing", 1)
            .await
            .unwrap()
            .is_empty()
    );
    let direct_sessions = repositories
        .with_repo_storage_lock("fenced", || async {
            Ok::<_, PostgresError>(
                db.query_one_raw(Statement::from_string(
                    DatabaseBackend::Postgres,
                    "SELECT count(*) AS sessions FROM pg_stat_activity WHERE application_name = 'scope-direct'"
                        .to_string(),
                ))
                .await?
                .unwrap()
                .try_get::<i64>("", "sessions")?,
            )
        })
        .await
        .unwrap();
    assert_eq!(direct_sessions, 1);
    pooled_store.read_db.close_by_ref().await.unwrap();
    assert!(pooled_store.admin().readiness_check().await.is_err());
    pooled_store
        .admin()
        .primary_readiness_check()
        .await
        .unwrap();
    assert!(
        repositories
            .github_workflow_names("nobody/missing", 1)
            .await
            .is_err()
    );
    assert!(
        repositories
            .owner_profile("nobody", None)
            .await
            .unwrap()
            .is_none()
    );

    db.execute_unprepared(
        "
            INSERT INTO seaql_migrations (version, applied_at)
            VALUES ('m9999_unknown', 0)
        ",
    )
    .await
    .unwrap();
    assert!(worker_store.admin().readiness_check().await.is_err());
}

#[tokio::test]
async fn migration_statement_timeout_rolls_back_schema_and_ledger() {
    use sea_orm::TransactionTrait;

    let (_target, db, _lease) = isolated_database().await;
    let before = migrations::plan(db.as_ref()).await.unwrap();
    let blocker = db.begin().await.unwrap();
    blocker
        .execute_unprepared(
            "SELECT pg_advisory_xact_lock(hashtextextended('scope:metadata-extension:pg_trgm', 0))",
        )
        .await
        .unwrap();

    let error = migrations::apply_in_maintenance(
        db.as_ref(),
        migrations::MigrationLimits {
            lock_timeout_seconds: 10,
            statement_timeout_seconds: 1,
        },
    )
    .await
    .unwrap_err();
    blocker.rollback().await.unwrap();

    assert!(error.to_string().contains("statement timeout"), "{error}");
    assert_eq!(migrations::plan(db.as_ref()).await.unwrap(), before);
    assert!(!relation_exists(db.as_ref(), "seaql_migrations").await);
    assert!(!relation_exists(db.as_ref(), "scope_users").await);
    migrations::apply_in_maintenance(db.as_ref(), Default::default())
        .await
        .unwrap();
    migrations::assert_exact_state(db.as_ref()).await.unwrap();
}

#[tokio::test]
async fn migration_lock_timeout_preserves_unapplied_inventory() {
    use sea_orm::TransactionTrait;

    let (_target, db, _lease) = isolated_database().await;
    let blocker = db.begin().await.unwrap();
    blocker
        .execute_unprepared(
            "SELECT pg_advisory_xact_lock(hashtextextended(
                'scope:metadata-migrations:' || current_schema(), 0
            ))",
        )
        .await
        .unwrap();
    let error = migrations::apply_in_maintenance(
        db.as_ref(),
        migrations::MigrationLimits {
            lock_timeout_seconds: 1,
            statement_timeout_seconds: 10,
        },
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("lock timeout"), "{error}");
    assert!(!relation_exists(db.as_ref(), "seaql_migrations").await);
    blocker.rollback().await.unwrap();
    migrations::apply_in_maintenance(db.as_ref(), Default::default())
        .await
        .unwrap();
    migrations::assert_exact_state(db.as_ref()).await.unwrap();
}

#[tokio::test]
async fn preflight_requires_empty_schema_for_an_empty_ledger_without_persisting_metadata() {
    let (_target, db, _lease) = isolated_database().await;
    let before = migrations::plan(db.as_ref()).await.unwrap();
    assert!(before.applied.is_empty());
    assert_eq!(
        migrations::preflight(&db, Default::default())
            .await
            .unwrap(),
        before
    );
    assert!(!relation_exists(&db, "seaql_migrations").await);
    assert!(!relation_exists(&db, "scope_users").await);
    assert!(!relation_exists(&db, "pg_temp.scope_baseline_expression_inventory").await);

    db.execute_unprepared(
        "CREATE TABLE untracked (id integer CHECK (id > 0)); INSERT INTO untracked VALUES (7)",
    )
    .await
    .unwrap();
    let error = migrations::preflight(&db, Default::default())
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("requires an empty schema"),
        "{error}"
    );
    assert_eq!(migrations::plan(db.as_ref()).await.unwrap(), before);
    assert!(!relation_exists(&db, "seaql_migrations").await);
    assert!(!relation_exists(&db, "scope_users").await);
    assert!(!relation_exists(&db, "pg_temp.scope_baseline_expression_inventory").await);
    let retained = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT id FROM untracked",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<i32>("", "id")
        .unwrap();
    assert_eq!(retained, 7);
}
