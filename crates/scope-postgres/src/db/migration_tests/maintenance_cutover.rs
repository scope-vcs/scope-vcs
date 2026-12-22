use super::*;
use crate::db::{MetadataPoolConfig, connect_postgres_store};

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
async fn a_running_release_can_restart_only_when_every_newer_migration_is_additive() {
    let (target, db, _lease) = isolated_database().await;
    migrations::apply_in_maintenance(db.as_ref(), Default::default())
        .await
        .unwrap();
    let connect = || connect_postgres_store(MetadataPoolConfig::new(target.schema_database_url()));
    let running = connect().await.unwrap();

    let additive = [LATEST_MIGRATIONS, &["m9998_additive_table"]].concat();
    replace_ledger(db.as_ref(), &additive).await;
    running.admin().readiness_check().await.unwrap();
    connect().await.unwrap();
    assert!(migrations::assert_exact_state(db.as_ref()).await.is_err());

    let missing_known = [&LATEST_MIGRATIONS[1..], &["m9998_additive_table"]].concat();
    for refused in [
        [additive.as_slice(), &["m9999_breaking_column"]].concat(),
        [LATEST_MIGRATIONS, &["m9999_undeclared"]].concat(),
        missing_known,
    ] {
        replace_ledger(db.as_ref(), &refused).await;
        assert!(running.admin().readiness_check().await.is_err());
        assert!(connect().await.is_err());
    }
}
