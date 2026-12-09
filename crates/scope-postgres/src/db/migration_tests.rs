use super::{
    TestDatabaseTarget,
    test_support::{TestSchemaLease, connect_isolated_test_database},
};
use crate::migrations;
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use sea_orm_migration::MigratorTrait;
use std::sync::Arc;

mod current_schema_baseline;
mod drop_legacy_cleanup_tables;
mod drop_legacy_git_tables;
mod maintenance_cutover;
mod require_native_vcs;
mod runtime_role_cluster;

const NATIVE_VCS_GATE: &str = "m0143_require_native_vcs";
const LEGACY_GIT_TABLE_DROP: &str = "m0144_drop_legacy_git_tables";
const LEGACY_CLEANUP_TABLE_DROP: &str = "m0145_drop_legacy_cleanup_tables";

pub(super) async fn migrate_before(db: &DatabaseConnection, name: &str) {
    let pending = migrations::Migrator::get_pending_migrations(db)
        .await
        .unwrap();
    let before = pending
        .iter()
        .position(|migration| migration.name() == name)
        .unwrap_or_else(|| panic!("pending migrations should include {name}"));
    if before > 0 {
        migrations::Migrator::up(db, Some(before as u32))
            .await
            .unwrap();
    }
}

pub(super) async fn migrate_before_native_gate(db: &DatabaseConnection) {
    migrate_before(db, NATIVE_VCS_GATE).await;
}

pub(super) async fn migrate_through_native_gate_keeping_legacy_tables(db: &DatabaseConnection) {
    migrate_before_native_gate(db).await;
    db.execute_unprepared("UPDATE scope_repositories SET vcs_backend = 'native'")
        .await
        .unwrap();
    migrate_before(db, LEGACY_GIT_TABLE_DROP).await;
}

pub(super) async fn migrate_before_cleanup_table_drop(db: &DatabaseConnection) {
    migrate_before(db, LEGACY_CLEANUP_TABLE_DROP).await;
}

pub(super) async fn isolated_database() -> (
    TestDatabaseTarget,
    Arc<DatabaseConnection>,
    Arc<TestSchemaLease>,
) {
    let target = TestDatabaseTarget::required().unwrap();
    let (db, lease) = connect_isolated_test_database(&target).await.unwrap();
    (target, db, lease)
}

pub(super) fn migrated_store() -> super::MetadataStore {
    super::MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap()
}

pub(super) async fn relation_exists(db: &DatabaseConnection, relation: &str) -> bool {
    db.query_one_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT to_regclass($1) IS NOT NULL AS exists",
        [relation.into()],
    ))
    .await
    .unwrap()
    .unwrap()
    .try_get::<bool>("", "exists")
    .unwrap()
}

pub(super) async fn applied_versions(db: &DatabaseConnection) -> Vec<String> {
    db.query_all_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT version FROM seaql_migrations ORDER BY version".to_string(),
    ))
    .await
    .unwrap()
    .into_iter()
    .map(|row| row.try_get::<String>("", "version").unwrap())
    .collect()
}

async fn representative_business_snapshot(db: &DatabaseConnection) -> String {
    db.query_one_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "
            SELECT jsonb_build_object(
                'users', (SELECT jsonb_agg(to_jsonb(item) ORDER BY id) FROM scope_users item),
                'auth', (
                    SELECT jsonb_agg(to_jsonb(item) ORDER BY provider, subject)
                    FROM scope_auth_identities item
                ),
                'repositories', (
                    SELECT jsonb_agg(
                        to_jsonb(item) - 'content_version' - 'vcs_backend'
                        ORDER BY id
                    )
                    FROM scope_repositories item
                ),
                'requests', (
                    SELECT jsonb_agg(to_jsonb(item) ORDER BY id)
                    FROM scope_requests item
                )
            )::text AS value
        "
        .to_string(),
    ))
    .await
    .unwrap()
    .unwrap()
    .try_get::<String>("", "value")
    .unwrap()
}

#[tokio::test]
async fn reapplying_latest_migrations_is_a_data_preserving_noop() {
    let (_target, db, _lease) = isolated_database().await;
    migrations::apply_in_maintenance(db.as_ref(), Default::default())
        .await
        .unwrap();
    migrations::assert_exact_state(db.as_ref()).await.unwrap();
    db.execute_unprepared(
        "
            INSERT INTO scope_users (id, handle, email, email_verified)
            VALUES ('user_latest', 'latest', 'latest@scope.test', TRUE)
        ",
    )
    .await
    .unwrap();
    let before = representative_business_snapshot(db.as_ref()).await;

    migrations::apply_in_maintenance(db.as_ref(), Default::default())
        .await
        .unwrap();

    assert_eq!(representative_business_snapshot(db.as_ref()).await, before);
    migrations::assert_exact_state(db.as_ref()).await.unwrap();
}

#[tokio::test]
async fn concurrent_maintenance_migration_attempts_serialize() {
    let (_target, db, _lease) = isolated_database().await;

    let (first, second) = tokio::join!(
        migrations::apply_in_maintenance(db.as_ref(), Default::default()),
        migrations::apply_in_maintenance(db.as_ref(), Default::default())
    );

    first.unwrap();
    second.unwrap();
    migrations::assert_exact_state(db.as_ref()).await.unwrap();
}

#[tokio::test]
async fn exact_state_check_is_read_only_and_rejects_behind_and_ahead() {
    let (_target, db, _lease) = isolated_database().await;

    assert!(migrations::assert_exact_state(db.as_ref()).await.is_err());
    assert!(!relation_exists(db.as_ref(), "seaql_migrations").await);

    migrations::apply_in_maintenance(db.as_ref(), Default::default())
        .await
        .unwrap();
    db.execute_unprepared(
        "DELETE FROM seaql_migrations WHERE version = 'm0084_current_schema_baseline'",
    )
    .await
    .unwrap();
    assert!(migrations::assert_exact_state(db.as_ref()).await.is_err());

    db.execute_unprepared(
        "
            INSERT INTO seaql_migrations (version, applied_at)
            VALUES ('m0084_current_schema_baseline', 0), ('m9999_unknown', 0)
        ",
    )
    .await
    .unwrap();
    assert!(migrations::assert_exact_state(db.as_ref()).await.is_err());
}
