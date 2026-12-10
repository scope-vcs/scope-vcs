use super::current_schema_baseline::{baseline_database, sequence_state};
use super::*;
use crate::db::{MetadataPoolConfig, connect_postgres_store};

async fn retained_bridged_database(db: &DatabaseConnection) -> Vec<&'static str> {
    baseline_database(db).await;
    db.execute_unprepared("GRANT SELECT ON scope_users, scope_repositories TO PUBLIC")
        .await
        .unwrap();
    let bridged = BRIDGED_LEDGER.lines().collect::<Vec<_>>();
    replace_ledger(db, &bridged).await;
    bridged
}

async fn table_grants(db: &DatabaseConnection) -> String {
    db.query_one_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT COALESCE(jsonb_object_agg(relname, relacl::text ORDER BY relname), '{}')::text AS grants
         FROM pg_class
         WHERE relnamespace = current_schema()::regnamespace AND relacl IS NOT NULL",
    ))
    .await
    .unwrap()
    .unwrap()
    .try_get::<String>("", "grants")
    .unwrap()
}

#[test]
fn the_bridged_ledger_is_the_exact_previous_inventory() {
    let bridged = BRIDGED_LEDGER.lines().collect::<Vec<_>>();
    assert_eq!(bridged.len(), 62);
    assert_eq!(bridged.first(), Some(&"m0084_current_schema_baseline"));
    assert_eq!(bridged.last(), Some(&"m0145_drop_legacy_cleanup_tables"));
    assert!(bridged.is_sorted());
    assert!(BRIDGED_LEDGER.ends_with('\n'));
}

#[tokio::test]
async fn the_bridge_replaces_the_previous_ledger_after_verifying_the_schema() {
    let (target, db, _lease) = isolated_database().await;
    let bridged = retained_bridged_database(&db).await;
    let before = representative_business_snapshot(&db).await;
    let sequence = sequence_state(&db).await;
    let grants = table_grants(&db).await;
    assert_ne!(grants, "{}");

    let plan = migrations::plan(db.as_ref()).await.unwrap();
    assert_eq!(plan.applied, bridged);
    assert_eq!(
        plan.pending
            .iter()
            .map(|migration| migration.name.as_str())
            .collect::<Vec<_>>(),
        LATEST_MIGRATIONS
    );
    assert!(!plan.exact);
    let startup_error = migrations::assert_exact_state(db.as_ref())
        .await
        .unwrap_err();
    assert!(
        startup_error
            .to_string()
            .contains("does not match this binary"),
        "{startup_error}"
    );
    let pool = || MetadataPoolConfig::new(target.schema_database_url());
    assert!(connect_postgres_store(pool()).await.is_err());
    assert_eq!(
        migrations::preflight(&db, Default::default())
            .await
            .unwrap(),
        plan
    );
    assert_eq!(applied_versions(&db).await, bridged);

    migrations::apply_in_maintenance(db.as_ref(), Default::default())
        .await
        .unwrap();

    assert_eq!(applied_versions(&db).await, LATEST_MIGRATIONS);
    assert_eq!(representative_business_snapshot(&db).await, before);
    assert_eq!(sequence_state(&db).await, sequence);
    assert_eq!(table_grants(&db).await, grants);
    let completed = migrations::plan(db.as_ref()).await.unwrap();
    assert!(completed.exact);
    assert_eq!(
        migrations::preflight(&db, Default::default())
            .await
            .unwrap(),
        completed
    );
    connect_postgres_store(pool()).await.unwrap();
}

#[tokio::test]
async fn the_bridge_refuses_schema_drift_without_changing_the_ledger() {
    for drift in [
        "ALTER TABLE scope_repositories DROP CONSTRAINT scope_repositories_vcs_backend",
        "DROP INDEX idx_scope_repositories_owner_name",
        "CREATE TABLE scope_git_heads (repo_id text)",
    ] {
        let (_target, db, _lease) = isolated_database().await;
        let bridged = retained_bridged_database(&db).await;
        db.execute_unprepared(drift).await.unwrap();
        let before = representative_business_snapshot(&db).await;

        for error in [
            migrations::preflight(&db, Default::default())
                .await
                .unwrap_err(),
            migrations::apply_in_maintenance(db.as_ref(), Default::default())
                .await
                .unwrap_err(),
        ] {
            assert!(
                error.to_string().contains("schema drift"),
                "{drift}: {error}"
            );
        }
        assert_eq!(applied_versions(&db).await, bridged);
        assert_eq!(representative_business_snapshot(&db).await, before);
    }
}
