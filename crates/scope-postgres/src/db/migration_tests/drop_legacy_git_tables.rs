use super::*;

const DROP: &str = "m0144_drop_legacy_git_tables";

const DROPPED: [&str; 21] = [
    "scope_git_compaction_jobs",
    "scope_git_fetch_advertisements",
    "scope_git_heads",
    "scope_git_pool_packs",
    "scope_git_segment_uploads",
    "scope_live_files",
    "scope_logical_commits",
    "scope_file_changes",
    "scope_merge_turn_leases",
    "scope_merge_turn_waiters",
    "scope_projection_files",
    "scope_projection_read_models",
    "scope_projection_trees",
    "scope_repository_history_entries",
    "scope_repository_history_payloads",
    "scope_repository_landing_files",
    "scope_visibility_change_sets",
    "scope_visibility_changes",
    "scope_request_revision_context_receipts",
    "scope_repository_first_push_tokens",
    "scope_repository_git_push_tokens",
];

const KEPT: [&str; 12] = [
    "scope_repositories",
    "scope_requests",
    "scope_request_revisions",
    "scope_object_references",
    "scope_orphan_object_jobs",
    "scope_repo_storage_cleanup_jobs",
    "scope_vcs_main_states",
    "scope_vcs_zone_frontiers",
    "scope_vcs_objects",
    "scope_request_media_attachments",
    "scope_github_connections",
    "scope_dependency_analysis_jobs",
];

async fn native_repository_before_the_drop() -> (Arc<DatabaseConnection>, Arc<TestSchemaLease>) {
    let (_target, db, lease) = isolated_database().await;
    migrate_through_native_gate_keeping_legacy_tables(&db).await;
    db.execute_unprepared(
        "INSERT INTO scope_users (id, handle, email, email_verified)
            VALUES ('owner', 'owner', 'owner@example.test', TRUE);
         INSERT INTO scope_repositories (
            id, owner_handle, name, owner_user_id, publication_state, change_version,
            content_version, repo_config, policy, incarnation_id, vcs_backend
         ) VALUES ('owner/native', 'owner', 'native', 'owner', 'Ready', 3, 2, '{}', '{}',
             'repoi_native', 'native');
         INSERT INTO scope_vcs_main_states (repo_id, main_oid, repo_seq)
            VALUES ('owner/native', repeat('a', 40), 1);
         INSERT INTO scope_object_references (object_key, ref_kind, ref_id)
            VALUES ('{\"kind\":\"blob_sha256\"}', 'file_change', 'owner/native:rv1:0:new');
         INSERT INTO scope_live_files (repo_id, path, content, view)
            VALUES ('owner/native', '/legacy.txt', '{}'::jsonb, 'public');",
    )
    .await
    .unwrap();
    (db, lease)
}

async fn kept_rows(db: &DatabaseConnection) -> String {
    db.query_one_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT jsonb_build_object(
            'repositories', (SELECT jsonb_agg(to_jsonb(item) ORDER BY id) FROM scope_repositories item),
            'main_states', (SELECT jsonb_agg(to_jsonb(item) ORDER BY repo_id, main_oid)
                FROM scope_vcs_main_states item),
            'references', (SELECT jsonb_agg(to_jsonb(item) ORDER BY ref_id)
                FROM scope_object_references item)
         )::text AS value"
            .to_string(),
    ))
    .await
    .unwrap()
    .unwrap()
    .try_get::<String>("", "value")
    .unwrap()
}

async fn vcs_backend_default(db: &DatabaseConnection) -> String {
    db.query_one_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT column_default FROM information_schema.columns
         WHERE table_schema = current_schema() AND table_name = 'scope_repositories'
           AND column_name = 'vcs_backend'"
            .to_string(),
    ))
    .await
    .unwrap()
    .unwrap()
    .try_get::<String>("", "column_default")
    .unwrap()
}

#[tokio::test]
async fn m0144_drops_every_legacy_git_table_and_keeps_native_data() {
    let (db, _lease) = native_repository_before_the_drop().await;
    for table in DROPPED {
        assert!(relation_exists(&db, table).await, "{table}");
    }
    let before = kept_rows(&db).await;
    let business = representative_business_snapshot(&db).await;

    migrations::Migrator::up(db.as_ref(), None).await.unwrap();

    assert!(applied_versions(&db).await.iter().any(|name| name == DROP));
    migrations::assert_exact_state(db.as_ref()).await.unwrap();
    for table in DROPPED {
        assert!(!relation_exists(&db, table).await, "{table}");
    }
    for table in KEPT {
        assert!(relation_exists(&db, table).await, "{table}");
    }
    assert_eq!(kept_rows(&db).await, before);
    assert_eq!(representative_business_snapshot(&db).await, business);
}

#[tokio::test]
async fn m0144_makes_postgres_enforce_native_repositories() {
    let (db, _lease) = native_repository_before_the_drop().await;
    migrations::Migrator::up(db.as_ref(), None).await.unwrap();

    assert!(vcs_backend_default(&db).await.starts_with("'native'"));
    db.execute_unprepared(
        "INSERT INTO scope_repositories (
            id, owner_handle, name, owner_user_id, publication_state, change_version,
            content_version, repo_config, policy, incarnation_id
         ) VALUES ('owner/defaulted', 'owner', 'defaulted', 'owner', 'Ready', 1, 1, '{}', '{}',
             'repoi_defaulted')",
    )
    .await
    .unwrap();
    let backend = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT vcs_backend FROM scope_repositories WHERE id = 'owner/defaulted'".to_string(),
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<String>("", "vcs_backend")
        .unwrap();
    assert_eq!(backend, "native");
    let error = db
        .execute_unprepared(
            "UPDATE scope_repositories SET vcs_backend = 'git' WHERE id = 'owner/native'",
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("scope_repositories_vcs_backend"), "{error}");
}

#[tokio::test]
async fn m0144_refuses_to_drop_tables_while_a_legacy_repository_remains() {
    let (db, _lease) = native_repository_before_the_drop().await;
    db.execute_unprepared(
        "INSERT INTO scope_repositories (
            id, owner_handle, name, owner_user_id, publication_state, change_version,
            content_version, repo_config, policy, incarnation_id, vcs_backend
         ) VALUES ('owner/legacy', 'owner', 'legacy', 'owner', 'Ready', 1, 1, '{}', '{}',
             'repoi_legacy', 'git')",
    )
    .await
    .unwrap();

    let error = migrations::Migrator::up(db.as_ref(), None)
        .await
        .unwrap_err()
        .to_string();

    assert!(error.contains(DROP), "{error}");
    assert!(!applied_versions(&db).await.iter().any(|name| name == DROP));
    for table in DROPPED {
        assert!(relation_exists(&db, table).await, "{table}");
    }
}
