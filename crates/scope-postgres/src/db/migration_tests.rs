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
    "m0153_slab_location_metadata",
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

#[tokio::test]
async fn m0153_preserves_legacy_rows_and_rejects_mixed_null_slab_metadata() {
    let (_target, db, _lease) = isolated_database().await;
    current_schema_baseline::baseline_database(db.as_ref()).await;
    migrations::Migrator::up(db.as_ref(), Some((LATEST_MIGRATIONS.len() - 2) as u32))
        .await
        .unwrap();
    assert_eq!(
        applied_versions(db.as_ref()).await,
        LATEST_MIGRATIONS[..LATEST_MIGRATIONS.len() - 1]
    );

    db.execute_unprepared(
        "INSERT INTO scope_vcs_slabs (
             repo_id, incarnation_id, zone_id, slab_id, object_key,
             key_version, min_seq, max_seq, compressed_bytes, created_at_unix
         ) VALUES (
             'retained-repo', 'retained-incarnation', 'public', 'legacy-slab',
             'native/retained-repo/retained-incarnation/public/slabs/legacy-slab',
             1, 1, 1, 1024, 1
         );
         INSERT INTO scope_vcs_objects (
             repo_id, zone_id, object_id, storage_kind, slab_id, inline_bytes, size_bytes
         ) VALUES
             ('retained-repo', 'public', 'legacy-slab-obj', 'slab', 'legacy-slab', NULL, 64),
             ('retained-repo', 'public', 'legacy-inline-obj', 'inline', NULL, decode('0102', 'hex'), 2);",
    )
    .await
    .unwrap();

    migrations::apply_in_maintenance(db.as_ref(), Default::default())
        .await
        .unwrap();
    migrations::assert_exact_state(db.as_ref()).await.unwrap();

    let unvalidated = db
        .pg_one(
            "SELECT COUNT(*)::bigint AS count
             FROM pg_constraint
             WHERE connamespace = current_schema()::regnamespace
               AND conname IN (
                   'scope_vcs_slabs_location_metadata',
                   'scope_vcs_objects_frame_location'
               )
               AND NOT convalidated",
            [],
        )
        .await
        .unwrap()
        .unwrap()
        .col::<i64>("count")
        .unwrap();
    assert_eq!(unvalidated, 2);

    db.execute_unprepared(
        "UPDATE scope_vcs_slabs
         SET compressed_bytes = compressed_bytes
         WHERE repo_id = 'retained-repo' AND zone_id = 'public' AND slab_id = 'legacy-slab';
         UPDATE scope_vcs_objects
         SET size_bytes = size_bytes
         WHERE repo_id = 'retained-repo' AND zone_id = 'public'
           AND object_id IN ('legacy-slab-obj', 'legacy-inline-obj');
         INSERT INTO scope_vcs_objects (
             repo_id, zone_id, object_id, storage_kind, slab_id, inline_bytes, size_bytes,
             slab_frame_index, slab_frame_offset
         ) VALUES (
             'retained-repo', 'public', 'legacy-null-insert', 'slab', 'legacy-slab', NULL, 64,
             NULL, NULL
         );",
    )
    .await
    .unwrap();

    db.execute_unprepared(
        "UPDATE scope_vcs_slabs
         SET wrapped_key = decode(repeat('ab', 60), 'hex'),
             frame_table = decode(repeat('cd', 17), 'hex')
         WHERE repo_id = 'retained-repo' AND zone_id = 'public' AND slab_id = 'legacy-slab';
         UPDATE scope_vcs_objects
         SET slab_frame_index = 0, slab_frame_offset = 0
         WHERE repo_id = 'retained-repo' AND zone_id = 'public'
           AND object_id = 'legacy-slab-obj';
         UPDATE scope_vcs_objects
         SET slab_frame_index = 16777215, slab_frame_offset = 42
         WHERE repo_id = 'retained-repo' AND zone_id = 'public'
           AND object_id = 'legacy-slab-obj';",
    )
    .await
    .unwrap();

    for invalid_object_sql in [
        "UPDATE scope_vcs_objects SET slab_frame_index = 0, slab_frame_offset = NULL WHERE object_id = 'legacy-slab-obj'",
        "UPDATE scope_vcs_objects SET slab_frame_index = NULL, slab_frame_offset = 0 WHERE object_id = 'legacy-slab-obj'",
        "INSERT INTO scope_vcs_objects (repo_id, zone_id, object_id, storage_kind, slab_id, inline_bytes, size_bytes, slab_frame_index, slab_frame_offset) VALUES ('retained-repo', 'public', 'mixed-null-offset', 'slab', 'legacy-slab', NULL, 64, 0, NULL)",
        "INSERT INTO scope_vcs_objects (repo_id, zone_id, object_id, storage_kind, slab_id, inline_bytes, size_bytes, slab_frame_index, slab_frame_offset) VALUES ('retained-repo', 'public', 'mixed-null-index', 'slab', 'legacy-slab', NULL, 64, NULL, 0)",
        "UPDATE scope_vcs_objects SET slab_frame_index = 0, slab_frame_offset = NULL WHERE object_id = 'legacy-inline-obj'",
        "UPDATE scope_vcs_objects SET slab_frame_index = NULL, slab_frame_offset = 0 WHERE object_id = 'legacy-inline-obj'",
        "UPDATE scope_vcs_objects SET slab_frame_index = 0, slab_frame_offset = 0 WHERE object_id = 'legacy-inline-obj'",
        "UPDATE scope_vcs_objects SET slab_frame_index = -1, slab_frame_offset = 0 WHERE object_id = 'legacy-slab-obj'",
        "UPDATE scope_vcs_objects SET slab_frame_index = 16777216, slab_frame_offset = 0 WHERE object_id = 'legacy-slab-obj'",
        "UPDATE scope_vcs_objects SET slab_frame_index = 0, slab_frame_offset = -1 WHERE object_id = 'legacy-slab-obj'",
    ] {
        let error = db.execute_unprepared(invalid_object_sql).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("scope_vcs_objects_frame_location"),
            "{invalid_object_sql}: {error}"
        );
    }

    for invalid_slab_sql in [
        "UPDATE scope_vcs_slabs SET wrapped_key = decode(repeat('ab', 60), 'hex'), frame_table = NULL WHERE slab_id = 'legacy-slab'",
        "UPDATE scope_vcs_slabs SET wrapped_key = NULL, frame_table = decode(repeat('cd', 17), 'hex') WHERE slab_id = 'legacy-slab'",
        "UPDATE scope_vcs_slabs SET wrapped_key = decode(repeat('ab', 59), 'hex'), frame_table = decode(repeat('cd', 17), 'hex') WHERE slab_id = 'legacy-slab'",
        "UPDATE scope_vcs_slabs SET wrapped_key = decode(repeat('ab', 60), 'hex'), frame_table = decode(repeat('cd', 18), 'hex') WHERE slab_id = 'legacy-slab'",
    ] {
        let error = db.execute_unprepared(invalid_slab_sql).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("scope_vcs_slabs_location_metadata"),
            "{invalid_slab_sql}: {error}"
        );
    }
}
