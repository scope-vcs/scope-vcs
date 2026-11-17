use super::*;

#[tokio::test]
async fn pending_rebuild_jobs_move_to_the_projection_rebuild_queue() {
    let (_target, db, _lease) = isolated_database().await;
    let previous_count = migrations::Migrator::migrations()
        .iter()
        .position(|migration| migration.name() == "m0115_projection_rebuild_queue")
        .unwrap();
    migrations::Migrator::up(db.as_ref(), Some(previous_count as u32))
        .await
        .unwrap();
    db.execute_unprepared(
        r#"
        INSERT INTO scope_users VALUES ('owner', 'owner', 'owner@example.test', TRUE);
        INSERT INTO scope_repositories (id, owner_handle, name, owner_user_id, publication_state,
            change_version, content_version, repo_config, policy, incarnation_id)
        VALUES
            ('owner/pending', 'owner', 'pending', 'owner', 'Ready', 3, 3, '{}', '{}', 'repoi_pending'),
            ('owner/done', 'owner', 'done', 'owner', 'Ready', 1, 1, '{}', '{}', 'repoi_done');
        INSERT INTO scope_outbox_jobs (id, idempotency_key, kind, repo_id, repo_version, payload,
            state, attempts, next_run_at_unix, created_at_unix, updated_at_unix, completed_at_unix)
        VALUES
            ('older', 'older', 'projection_read_model_rebuild', 'owner/pending', 2, '{}', 'ready', 0, 20, 1, 1, NULL),
            ('newer', 'newer', 'projection_read_model_rebuild', 'owner/pending', 3, '{}', 'ready', 0, 30, 1, 1, NULL),
            ('done', 'done', 'projection_read_model_rebuild', 'owner/done', 1, '{}', 'succeeded', 0, 1, 1, 1, 1);
        "#,
    )
    .await
    .unwrap();

    migrations::Migrator::up(db.as_ref(), None).await.unwrap();

    let queued = db
        .query_all_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT repo_id, content_version, attempts, next_attempt_at_unix
             FROM scope_projection_rebuilds",
        ))
        .await
        .unwrap()
        .into_iter()
        .map(|row| {
            (
                row.try_get::<String>("", "repo_id").unwrap(),
                row.try_get::<i64>("", "content_version").unwrap(),
                row.try_get::<i64>("", "attempts").unwrap(),
                row.try_get::<i64>("", "next_attempt_at_unix").unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(queued, [("owner/pending".to_string(), 3, 0, 30)]);
    assert!(!relation_exists(db.as_ref(), "scope_outbox_jobs").await);
}
