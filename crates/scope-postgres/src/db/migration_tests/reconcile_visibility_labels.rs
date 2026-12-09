use super::*;
use scope_domain::{
    repo_config::{RepoConfig, RepoConfigFileRule},
    views::ZoneId,
};

async fn legacy_repository_before(name: &str) -> (Arc<DatabaseConnection>, Arc<TestSchemaLease>) {
    let (_target, db, lease) = isolated_database().await;
    migrate_before(&db, name).await;
    let mut config = RepoConfig::with_default_zone(ZoneId::parse("public").unwrap());
    config.files.rules = vec![RepoConfigFileRule {
        path: "/secrets/**".to_string(),
        zone: ZoneId::parse("private").unwrap(),
    }];
    db.execute_unprepared(
        "INSERT INTO scope_users (id, handle, email, email_verified)
         VALUES ('legacy-owner', 'legacy-owner', 'legacy@example.test', TRUE)",
    )
    .await
    .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO scope_repositories (
            id, owner_handle, name, owner_user_id, publication_state,
            change_version, content_version, repo_config, policy, incarnation_id
         ) VALUES (
            'legacy-owner/repo', 'legacy-owner', 'repo', 'legacy-owner', 'Ready', 1, 1, $1::jsonb,
            '{\"default\":\"public\",\"rules\":[]}'::jsonb, 'repoi_legacy_repo'
         )",
        [serde_json::to_string(&config).unwrap().into()],
    ))
    .await
    .unwrap();
    (db, lease)
}

async fn applied(db: &DatabaseConnection, name: &str) -> bool {
    applied_versions(db)
        .await
        .iter()
        .any(|version| version == name)
}

#[tokio::test]
async fn label_reconciliation_refuses_repositories_that_still_hold_legacy_live_files() {
    let (db, _lease) = legacy_repository_before("m0123_reconcile_visibility_labels").await;
    db.execute_unprepared(
        "INSERT INTO scope_live_files (repo_id, path, content, view)
         VALUES ('legacy-owner/repo', '/Secrets/key.txt', '{}'::jsonb, 'public')",
    )
    .await
    .unwrap();

    let error = migrations::Migrator::up(db.as_ref(), None)
        .await
        .unwrap_err()
        .to_string();

    assert!(
        error.contains("m0123_reconcile_visibility_labels"),
        "{error}"
    );
    assert!(error.contains("legacy-owner/repo"), "{error}");
    assert!(!applied(&db, "m0123_reconcile_visibility_labels").await);
}

#[tokio::test]
async fn projection_fold_refuses_repositories_with_unfolded_legacy_history() {
    let (db, _lease) = legacy_repository_before("m0128_projection_trees").await;
    db.execute_unprepared(
        r#"INSERT INTO scope_logical_commits (
            repo_id, id, ordinal, origin, author_id, message, occurred_at_unix
         ) VALUES (
            'legacy-owner/repo', 'rv_push_1', 0,
            '{"kind":"CanonicalPush","source_head_oid":"2222222222222222222222222222222222222222"}'::jsonb,
            'legacy-owner', 'initial', 10
         )"#,
    )
    .await
    .unwrap();

    let error = migrations::Migrator::up(db.as_ref(), None)
        .await
        .unwrap_err()
        .to_string();

    assert!(error.contains("projection read model fold"), "{error}");
    assert!(error.contains("legacy-owner/repo"), "{error}");
    assert!(!applied(&db, "m0128_projection_trees").await);
}
