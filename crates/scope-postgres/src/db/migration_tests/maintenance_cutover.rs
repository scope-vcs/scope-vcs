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

async fn database_before_the_search_index() -> (Arc<DatabaseConnection>, Arc<TestSchemaLease>) {
    let (_target, db, lease) = isolated_database().await;
    migrations::apply_in_maintenance(db.as_ref(), Default::default())
        .await
        .unwrap();
    db.execute_unprepared(
        "DELETE FROM seaql_migrations WHERE version >= 'm0160';
         DROP TABLE scope_agent_connections, scope_request_sources, scope_request_approaches;
         ALTER TABLE scope_github_main_syncs DROP COLUMN ends_after_import, DROP COLUMN preserve_agent_tools;
         DROP INDEX idx_scope_requests_search, idx_scope_requests_current_check_evaluation,
             idx_scope_request_discussion_replies_quoted, idx_scope_request_auto_merge_request,
             idx_scope_requests_parent_revision, idx_scope_request_revisions_parent_revision,
             idx_scope_vcs_request_revisions_repo",
    )
    .await
    .unwrap();
    (db, lease)
}

async fn search_index_is_valid(db: &DatabaseConnection) -> Option<bool> {
    db.pg_scalar(
        "SELECT indisvalid FROM pg_index WHERE indexrelid = to_regclass('idx_scope_requests_search')",
        [],
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn requests_stay_writable_while_their_indexes_build() {
    use sea_orm::TransactionTrait;
    const WRITE: &str = "SET LOCAL lock_timeout = '5s'; UPDATE scope_requests SET title = title";

    let (db, _lease) = database_before_the_search_index().await;
    let unfinished_write = db.begin().await.unwrap();
    unfinished_write.execute_unprepared(WRITE).await.unwrap();
    let applying = tokio::spawn({
        let db = Arc::clone(&db);
        async move { migrations::apply_in_maintenance(db.as_ref(), Default::default()).await }
    });
    while search_index_is_valid(&db).await.is_none() {
        assert!(!applying.is_finished());
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    let next_write = db.begin().await.unwrap();
    next_write.execute_unprepared(WRITE).await.unwrap();
    next_write.commit().await.unwrap();
    assert_eq!(search_index_is_valid(&db).await, Some(false));

    unfinished_write.commit().await.unwrap();
    applying.await.unwrap().unwrap();
    assert_eq!(search_index_is_valid(&db).await, Some(true));
}

#[tokio::test]
async fn an_interrupted_index_build_is_replaced_even_by_two_releases_at_once() {
    use sea_orm::TransactionTrait;

    let (db, _lease) = database_before_the_search_index().await;
    let unfinished_write = db.begin().await.unwrap();
    unfinished_write
        .execute_unprepared("UPDATE scope_requests SET title = title")
        .await
        .unwrap();
    let give_up_early = migrations::MigrationLimits {
        lock_timeout_seconds: 1,
        ..Default::default()
    };
    migrations::apply_in_maintenance(db.as_ref(), give_up_early)
        .await
        .unwrap_err();
    unfinished_write.rollback().await.unwrap();
    assert_eq!(search_index_is_valid(&db).await, Some(false));
    assert!(migrations::assert_exact_state(db.as_ref()).await.is_err());

    let (first, second) = tokio::join!(
        migrations::apply_in_maintenance(db.as_ref(), Default::default()),
        migrations::apply_in_maintenance(db.as_ref(), Default::default()),
    );
    first.unwrap();
    second.unwrap();
    assert_eq!(search_index_is_valid(&db).await, Some(true));
    migrations::assert_exact_state(db.as_ref()).await.unwrap();
}
