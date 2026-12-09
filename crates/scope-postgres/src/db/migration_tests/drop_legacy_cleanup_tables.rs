use super::*;

const DROP: &str = "m0145_drop_legacy_cleanup_tables";

const DROPPED: [&str; 3] = [
    "scope_object_references",
    "scope_orphan_object_jobs",
    "scope_repo_storage_cleanup_jobs",
];

const KEPT: [&str; 22] = [
    "scope_repositories",
    "scope_repository_members",
    "scope_requests",
    "scope_request_revisions",
    "scope_request_events",
    "scope_vcs_main_states",
    "scope_vcs_zone_frontiers",
    "scope_vcs_zone_manifests",
    "scope_vcs_objects",
    "scope_vcs_path_versions",
    "scope_vcs_request_revisions",
    "scope_vcs_git_anchors",
    "scope_request_media_attachments",
    "scope_request_media_cleanup_jobs",
    "scope_github_connections",
    "scope_github_pull_requests",
    "scope_github_webhook_deliveries",
    "scope_dependency_analysis_jobs",
    "scope_users",
    "scope_auth_identities",
    "scope_cli_sessions",
    "scope_clerk_user_deletions",
];

const RUNTIME_ROLE_TABLES: i64 = 81;

async fn legacy_cleanup_rows_before_the_drop() -> (Arc<DatabaseConnection>, Arc<TestSchemaLease>) {
    let (_target, db, lease) = isolated_database().await;
    migrate_through_native_gate_keeping_legacy_tables(&db).await;
    migrate_before_cleanup_table_drop(&db).await;
    db.execute_unprepared(
        "INSERT INTO scope_users (id, handle, email, email_verified)
            VALUES ('owner', 'owner', 'owner@example.test', TRUE);
         INSERT INTO scope_repositories (
            id, owner_handle, name, owner_user_id, publication_state, change_version,
            content_version, repo_config, policy, incarnation_id
         ) VALUES ('owner/native', 'owner', 'native', 'owner', 'Ready', 3, 2, '{}', '{}',
             'repoi_native');
         INSERT INTO scope_vcs_main_states (repo_id, main_oid, repo_seq)
            VALUES ('owner/native', repeat('a', 40), 1);
         INSERT INTO scope_object_references (object_key, ref_kind, ref_id)
            VALUES ('legacy-object', 'file_change', 'owner/native:rv1:0:new');
         INSERT INTO scope_orphan_object_jobs (
            object_key, generation, sha256, git_oid, size_bytes, attempts, next_run_at_unix,
            created_at_unix, updated_at_unix
         ) VALUES ('legacy-object', 'gen', repeat('b', 64), repeat('c', 40), 1, 0, 1, 1, 1);
         INSERT INTO scope_repo_storage_cleanup_jobs (
            repo_id, generation, owner_handle, repo_name, attempts, next_run_at_unix,
            created_at_unix, updated_at_unix, incarnation_id
         ) VALUES ('owner/gone', 'gen', 'owner', 'gone', 0, 1, 1, 1, 'repoi_gone');",
    )
    .await
    .unwrap();
    (db, lease)
}

async fn main_states(db: &DatabaseConnection) -> String {
    db.query_one_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT (SELECT jsonb_agg(to_jsonb(item) ORDER BY repo_id, main_oid)
            FROM scope_vcs_main_states item)::text AS value"
            .to_string(),
    ))
    .await
    .unwrap()
    .unwrap()
    .try_get::<String>("", "value")
    .unwrap()
}

async fn application_table_count(db: &DatabaseConnection) -> i64 {
    db.query_one_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT count(*) AS tables FROM information_schema.tables
         WHERE table_schema = current_schema() AND table_type = 'BASE TABLE'"
            .to_string(),
    ))
    .await
    .unwrap()
    .unwrap()
    .try_get::<i64>("", "tables")
    .unwrap()
}

#[tokio::test]
async fn m0145_drops_the_legacy_cleanup_tables_and_keeps_every_runtime_table() {
    let (db, _lease) = legacy_cleanup_rows_before_the_drop().await;
    for table in DROPPED {
        assert!(relation_exists(&db, table).await, "{table}");
    }
    assert_eq!(
        application_table_count(&db).await,
        RUNTIME_ROLE_TABLES + DROPPED.len() as i64
    );
    let states = main_states(&db).await;
    let business = representative_business_snapshot(&db).await;

    migrations::Migrator::up(db.as_ref(), None).await.unwrap();

    assert_eq!(
        applied_versions(&db).await.last().map(String::as_str),
        Some(DROP)
    );
    migrations::assert_exact_state(db.as_ref()).await.unwrap();
    for table in DROPPED {
        assert!(!relation_exists(&db, table).await, "{table}");
    }
    for table in KEPT {
        assert!(relation_exists(&db, table).await, "{table}");
    }
    assert_eq!(application_table_count(&db).await, RUNTIME_ROLE_TABLES);
    assert_eq!(main_states(&db).await, states);
    assert_eq!(representative_business_snapshot(&db).await, business);
}

#[tokio::test]
async fn m0145_is_a_noop_when_the_legacy_cleanup_tables_are_already_gone() {
    let (db, _lease) = legacy_cleanup_rows_before_the_drop().await;
    db.execute_unprepared("DROP TABLE scope_orphan_object_jobs, scope_object_references")
        .await
        .unwrap();

    migrations::Migrator::up(db.as_ref(), None).await.unwrap();

    migrations::assert_exact_state(db.as_ref()).await.unwrap();
    for table in DROPPED {
        assert!(!relation_exists(&db, table).await, "{table}");
    }
    assert_eq!(application_table_count(&db).await, RUNTIME_ROLE_TABLES);
}
