use super::*;

#[tokio::test]
async fn existing_failures_stay_retryable_and_terminal_jobs_must_be_unleased_with_an_error() {
    let (_target, db, _lease) = isolated_database().await;
    let before_terminal_failures = migrations::Migrator::migrations()
        .iter()
        .position(|migration| migration.name() == "m0131_dependency_analysis_terminal_failures")
        .unwrap();
    migrations::Migrator::up(db.as_ref(), Some(before_terminal_failures as u32))
        .await
        .unwrap();
    db.execute_unprepared(
        r#"
        INSERT INTO scope_users (id, handle, email, email_verified)
            VALUES ('owner', 'owner', 'owner@example.test', TRUE);
        INSERT INTO scope_repositories (
            id, owner_handle, name, owner_user_id, publication_state, change_version,
            content_version, repo_config, policy, incarnation_id
        ) VALUES ('owner/repo', 'owner', 'repo', 'owner', 'Ready', 1, 1, '{}', '{}',
            'repoi_terminal_failures');
        INSERT INTO scope_dependency_analysis_jobs (
            repo_id, incarnation_id, repo_version, head_oid, analyzer_version, attempts,
            next_run_at_unix, last_error, created_at_unix, updated_at_unix
        ) VALUES ('owner/repo', 'repoi_terminal_failures', 1, repeat('a', 40), 'reader', 1,
            20, 'reader failed', 10, 10);
        INSERT INTO scope_dependency_reports (
            repo_id, incarnation_id, repo_version, head_oid, analyzer_version, report,
            completed_at_unix
        ) VALUES (
            'owner/repo', 'repoi_terminal_failures', 1, repeat('a', 40), 'scope-5',
            '{"commit_oid":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","analyzer_version":"scope-5","analyzed_file_count":1,"unsupported_files":[],"gaps":[],"findings":[{"source_path":"a.ts","target_path":"b.ts"}],"public_file_count":1}'::jsonb,
            10
        );
        "#,
    )
    .await
    .unwrap();

    migrations::Migrator::up(db.as_ref(), Some(1))
        .await
        .unwrap();

    let remaining_reports = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT count(*) AS count FROM scope_dependency_reports",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<i64>("", "count")
        .unwrap();
    assert_eq!(remaining_reports, 0);

    migrations::Migrator::up(db.as_ref(), None).await.unwrap();

    for dropped in ["scope_dependency_reports", "scope_dependency_analyses"] {
        let present = db
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Postgres,
                format!("SELECT to_regclass('public.{dropped}')::text AS name"),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get::<Option<String>>("", "name")
            .unwrap();
        assert_eq!(present, None, "{dropped} should be dropped by m0134");
    }

    let terminal = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT terminal_failure FROM scope_dependency_analysis_jobs",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<bool>("", "terminal_failure")
        .unwrap();
    assert!(!terminal);
    for invalid in [
        "UPDATE scope_dependency_analysis_jobs SET terminal_failure = TRUE, last_error = NULL",
        "UPDATE scope_dependency_analysis_jobs SET terminal_failure = TRUE,
            lease_generation = 'lease', lease_owner = 'worker', lease_expires_at_unix = 30",
    ] {
        assert!(db.execute_unprepared(invalid).await.is_err(), "{invalid}");
    }
    db.execute_unprepared("UPDATE scope_dependency_analysis_jobs SET terminal_failure = TRUE")
        .await
        .unwrap();
}
