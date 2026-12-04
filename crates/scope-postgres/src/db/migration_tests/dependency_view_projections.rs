use super::*;

const EXTRACTION_ROW: &str = r#"
    INSERT INTO scope_dependency_blob_extractions (
        repo_id, incarnation_id, blob_oid, extractor_version, extraction, updated_at_unix
    ) VALUES ('owner/repo', 'repoi_views', repeat('b', 40), 'js-ts@1', '{"imports":[]}', 10)
"#;

const VIEW_JOB_ROW: &str = r#"
    INSERT INTO scope_dependency_view_jobs (
        repo_id, view_id, incarnation_id, repo_version, head_oid, view_manifest_hash,
        extractor_versions_key, status, last_error, updated_at_unix
    ) VALUES ('owner/repo', 'public', 'repoi_views', 1, repeat('a', 40), 'manifest',
        'js-ts=1', 'pending', NULL, 10)
"#;

async fn count(db: &DatabaseConnection, table: &str) -> i64 {
    db.query_one_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        format!("SELECT count(*) AS count FROM {table}"),
    ))
    .await
    .unwrap()
    .unwrap()
    .try_get::<i64>("", "count")
    .unwrap()
}

fn view_job(status: &str, last_error: &str) -> String {
    format!(
        "INSERT INTO scope_dependency_view_jobs VALUES ('owner/repo', 'partners',
            'repoi_views', 1, repeat('a', 40), 'manifest', 'js-ts=1', {status}, {last_error}, 10)"
    )
}

#[tokio::test]
async fn m0133_dependency_view_projections_validate_rows_and_cascade_with_their_repository() {
    let (_target, db, _lease) = isolated_database().await;
    let before = migrations::Migrator::migrations()
        .iter()
        .position(|migration| migration.name() == "m0133_dependency_view_projections")
        .unwrap();
    migrations::Migrator::up(db.as_ref(), Some(before as u32))
        .await
        .unwrap();
    assert!(!relation_exists(&db, "scope_dependency_blob_extractions").await);
    assert!(!relation_exists(&db, "scope_dependency_view_jobs").await);
    db.execute_unprepared(
        r#"
        INSERT INTO scope_users (id, handle, email, email_verified)
            VALUES ('owner', 'owner', 'owner@example.test', TRUE);
        INSERT INTO scope_repositories (
            id, owner_handle, name, owner_user_id, publication_state, change_version,
            content_version, repo_config, policy, incarnation_id
        ) VALUES ('owner/repo', 'owner', 'repo', 'owner', 'Ready', 1, 1, '{}', '{}',
            'repoi_views');
        "#,
    )
    .await
    .unwrap();

    migrations::Migrator::up(db.as_ref(), None).await.unwrap();

    db.execute_unprepared(EXTRACTION_ROW).await.unwrap();
    assert!(db.execute_unprepared(EXTRACTION_ROW).await.is_err());
    db.execute_unprepared(VIEW_JOB_ROW).await.unwrap();
    assert!(db.execute_unprepared(VIEW_JOB_ROW).await.is_err());
    db.execute_unprepared(&view_job("'failed'", "'resolver crashed'"))
        .await
        .unwrap();
    for invalid in [
        "INSERT INTO scope_dependency_blob_extractions VALUES ('missing/repo', 'repoi_views',
            repeat('c', 40), 'js-ts@1', '{}', 10)"
            .to_string(),
        "INSERT INTO scope_dependency_blob_extractions VALUES ('owner/repo', 'repoi_views',
            ' ', 'js-ts@1', '{}', 10)"
            .to_string(),
        "INSERT INTO scope_dependency_blob_extractions VALUES ('owner/repo', 'repoi_views',
            repeat('c', 40), 'js-ts@1', NULL, 10)"
            .to_string(),
        view_job("'stalled'", "NULL").replace("'partners'", "'auditors'"),
        view_job("'failed'", "NULL").replace("'partners'", "'auditors'"),
        view_job("'terminal_failure'", "' '").replace("'partners'", "'auditors'"),
        view_job("'ready'", "'boom'").replace("'partners'", "'auditors'"),
        view_job("'ready'", "NULL")
            .replace("'partners'", "'auditors'")
            .replace(", 1, repeat", ", 0, repeat"),
    ] {
        assert!(db.execute_unprepared(&invalid).await.is_err(), "{invalid}");
    }
    assert_eq!(count(&db, "scope_dependency_blob_extractions").await, 1);
    assert_eq!(count(&db, "scope_dependency_view_jobs").await, 2);

    db.execute_unprepared("DELETE FROM scope_repositories WHERE id = 'owner/repo'")
        .await
        .unwrap();
    assert_eq!(count(&db, "scope_dependency_blob_extractions").await, 0);
    assert_eq!(count(&db, "scope_dependency_view_jobs").await, 0);
}
