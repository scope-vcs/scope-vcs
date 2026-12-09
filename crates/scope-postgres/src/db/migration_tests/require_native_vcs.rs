use super::*;

async fn legacy_and_native_repositories_at_the_gate() -> (
    TestDatabaseTarget,
    Arc<DatabaseConnection>,
    Arc<TestSchemaLease>,
) {
    let (target, db, lease) = isolated_database().await;
    migrate_before_native_gate(&db).await;
    db.execute_unprepared(
        "INSERT INTO scope_users (id, handle, email, email_verified)
            VALUES ('owner', 'owner', 'owner@example.test', TRUE);
         INSERT INTO scope_repositories (
            id, owner_handle, name, owner_user_id, publication_state, change_version,
            content_version, repo_config, policy, incarnation_id, vcs_backend
         ) VALUES
            ('owner/native', 'owner', 'native', 'owner', 'Ready', 1, 1, '{}', '{}',
             'repoi_native', 'native'),
            ('owner/legacy', 'owner', 'legacy', 'owner', 'Ready', 1, 1, '{}', '{}',
             'repoi_legacy', 'git');",
    )
    .await
    .unwrap();
    (target, db, lease)
}

async fn gate_applied(db: &DatabaseConnection) -> bool {
    db.query_one_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT EXISTS (
            SELECT 1 FROM seaql_migrations WHERE version = 'm0143_require_native_vcs'
         ) AS applied"
            .to_string(),
    ))
    .await
    .unwrap()
    .unwrap()
    .try_get::<bool>("", "applied")
    .unwrap()
}

#[tokio::test]
async fn m0143_refuses_to_migrate_while_a_repository_uses_the_legacy_git_backend() {
    let (_target, db, _lease) = legacy_and_native_repositories_at_the_gate().await;

    let error = migrations::Migrator::up(db.as_ref(), None)
        .await
        .unwrap_err()
        .to_string();

    assert!(error.contains("m0143_require_native_vcs"), "{error}");
    assert!(error.contains("owner/legacy"), "{error}");
    assert!(!error.contains("owner/native"), "{error}");
    assert!(!gate_applied(&db).await);
}

#[tokio::test]
async fn m0143_applies_once_every_repository_is_native_and_keeps_legacy_git_tables() {
    let (_target, db, _lease) = legacy_and_native_repositories_at_the_gate().await;
    db.execute_unprepared("UPDATE scope_repositories SET vcs_backend = 'native'")
        .await
        .unwrap();

    migrations::Migrator::up(db.as_ref(), None).await.unwrap();

    assert!(gate_applied(&db).await);
    for table in [
        "scope_git_heads",
        "scope_git_pool_packs",
        "scope_live_files",
    ] {
        assert!(relation_exists(&db, table).await, "{table}");
    }
}
