use super::*;

#[tokio::test]
async fn issue_imports_keep_their_skip_count_and_unfinished_ones_ask_to_import_again() {
    let (_target, db, _lease) = isolated_database().await;
    let before_asks = migrations::Migrator::migrations()
        .iter()
        .position(|migration| migration.name() == "m0124_native_request_asks")
        .unwrap();
    migrations::Migrator::up(db.as_ref(), Some(before_asks as u32))
        .await
        .unwrap();
    db.execute_unprepared(
        r#"
        INSERT INTO scope_users (id, handle, email, email_verified)
            VALUES ('owner', 'owner', 'owner@example.test', TRUE);
        INSERT INTO scope_repositories (
            id, owner_handle, name, owner_user_id, publication_state, change_version,
            content_version, repo_config, policy, incarnation_id
        ) VALUES
            ('owner/retrying', 'owner', 'retrying', 'owner', 'Ready', 1, 1, '{}', '{}',
                'repoi_import_counts_retrying'),
            ('owner/empty', 'owner', 'empty', 'owner', 'Ready', 1, 1, '{}', '{}',
                'repoi_import_counts_empty');
        INSERT INTO scope_github_accounts (github_user_id, login, account_type, updated_at_unix)
            VALUES (7, 'tomasz-k', 'User', 1);
        INSERT INTO scope_requests (
            id, repo_id, name, author_user_id, author_role, audience, base_kind,
            review_base_oid, base_version, main_ancestor_oid, head_oid, stack_status,
            stack_depth, title, description_markdown, activity_version, created_at_unix,
            updated_at_unix, asker_github_user_id, github_issue_number, ask_source_url,
            ask_text_markdown, asked_at_unix
        ) VALUES
            ('req_earlier_import', 'owner/retrying', 'gh-1', NULL, 'Public', 'public', 'Main',
                repeat('a',40), 1, repeat('a',40), repeat('a',40), 'main', 1,
                'Imported before', '', 1, 10, 10, 7, 1,
                'https://github.com/o/r/issues/1', '', 5),
            ('req_unfinished_import', 'owner/retrying', 'gh-2', NULL, 'Public', 'public', 'Main',
                repeat('a',40), 1, repeat('a',40), repeat('a',40), 'main', 1,
                'Imported by the unfinished import', '', 1, 30, 30, 7, 2,
                'https://github.com/o/r/issues/2', '', 6);
        INSERT INTO scope_github_issue_imports (
            repo_id, github_repository_id, view_id, state, attempts, imported_count,
            already_imported_count, skipped_issues, read_through_created_at_unix,
            read_through_issue_number, last_error, next_attempt_at_unix, queued_at_unix,
            finished_at_unix
        ) VALUES
            ('owner/retrying', 42, 'private', 'queued', 1, 1, 1,
                '[{"number": 3, "reason": "GitHub no longer has this issue."}]', 6, 2,
                'GitHub answered 502', 40, 20, NULL),
            ('owner/empty', 43, 'private', 'succeeded', 1, 0, 0, '[]', 0, 0, NULL, 15, 15, 16);
        "#,
    )
    .await
    .unwrap();

    migrations::Migrator::up(db.as_ref(), None).await.unwrap();

    let rows = db
        .query_all_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT repo_id, state, last_error, skipped_count, first_ask_number
               FROM scope_github_issue_imports
              ORDER BY repo_id",
        ))
        .await
        .unwrap()
        .into_iter()
        .map(|row| {
            (
                row.try_get::<String>("", "repo_id").unwrap(),
                row.try_get::<String>("", "state").unwrap(),
                row.try_get::<Option<String>>("", "last_error").unwrap(),
                row.try_get::<i32>("", "skipped_count").unwrap(),
                row.try_get::<i64>("", "first_ask_number").unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rows,
        [
            (
                "owner/empty".to_string(),
                "succeeded".to_string(),
                None,
                0,
                1
            ),
            (
                "owner/retrying".to_string(),
                "failed".to_string(),
                Some("Scope was updated during this import. Import again.".to_string()),
                1,
                3,
            ),
        ]
    );
    migrations::assert_exact_state(db.as_ref()).await.unwrap();
}
