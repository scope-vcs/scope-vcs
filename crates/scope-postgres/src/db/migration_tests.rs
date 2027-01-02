use super::{
    TestDatabaseTarget,
    test_support::{TestSchemaLease, connect_isolated_test_database},
};
use crate::db::sql::{PgConnExt, RowExt};
use crate::migrations;
use sea_orm::{ConnectionTrait, DatabaseConnection};
use sea_orm_migration::MigratorTrait;
use std::sync::Arc;

mod baseline_bridge;
mod current_schema_baseline;
mod maintenance_cutover;
mod runtime_role_cluster;

const LATEST_MIGRATIONS: &[&str] = &[
    "m0146_current_schema_baseline",
    "m0147_native_push_receipts",
    "m0148_native_history",
    "m0149_slab_replacement",
    "m0150_request_attachment_binding_history",
    "m0151_github_thread_resolutions",
    "m0152_request_check_build_scripts",
    "m0153_request_presentations",
    "m0154_repository_homes",
    "m0155_themes",
    "m0156_visibility_requests",
    "m0157_visibility_review",
    "m0158_additive_github_main_sync",
    "m0159_additive_request_git_tips",
    "m0160_additive_search_and_delete_indexes",
    "m0161_additive_github_import_once",
    "m0162_additive_request_approaches",
    "m0163_additive_agent_connections",
    "m0164_additive_import_agent_tools",
];
const BRIDGED_LEDGER: &str = include_str!("../migrations/m0146_bridged_ledger.txt");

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
    db.pg_one(
        "SELECT to_regclass($1) IS NOT NULL AS exists",
        [relation.into()],
    )
    .await
    .unwrap()
    .unwrap()
    .col::<bool>("exists")
    .unwrap()
}

pub(super) async fn applied_versions(db: &DatabaseConnection) -> Vec<String> {
    db.pg_all(
        "SELECT version FROM seaql_migrations ORDER BY version".to_string(),
        [],
    )
    .await
    .unwrap()
    .into_iter()
    .map(|row| row.col::<String>("version").unwrap())
    .collect()
}

pub(super) async fn replace_ledger(db: &DatabaseConnection, ledger: &[&str]) {
    db.execute_unprepared("DELETE FROM seaql_migrations")
        .await
        .unwrap();
    for name in ledger {
        db.pg_exec(
            "INSERT INTO seaql_migrations (version, applied_at) VALUES ($1, 1)",
            [(*name).into()],
        )
        .await
        .unwrap();
    }
}

async fn representative_business_snapshot(db: &DatabaseConnection) -> String {
    db.pg_one(
        "
            SELECT jsonb_build_object(
                'users', (SELECT jsonb_agg(to_jsonb(item) ORDER BY id) FROM scope_users item),
                'auth', (
                    SELECT jsonb_agg(to_jsonb(item) ORDER BY provider, subject)
                    FROM scope_auth_identities item
                ),
                'repositories', (
                    SELECT jsonb_agg(
                        jsonb_build_object('require_visibility_review', false)
                        || (to_jsonb(item) - 'content_version' - 'vcs_backend')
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
        [],
    )
    .await
    .unwrap()
    .unwrap()
    .col::<String>("value")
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
        "DELETE FROM seaql_migrations WHERE version = 'm0146_current_schema_baseline'",
    )
    .await
    .unwrap();
    assert!(migrations::assert_exact_state(db.as_ref()).await.is_err());

    db.execute_unprepared(
        "
            INSERT INTO seaql_migrations (version, applied_at)
            VALUES ('m0146_current_schema_baseline', 0), ('m9999_unknown', 0)
        ",
    )
    .await
    .unwrap();
    assert!(migrations::assert_exact_state(db.as_ref()).await.is_err());
}
