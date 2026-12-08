use super::*;

async fn failure(db: &DatabaseConnection, sql: &str) -> String {
    db.execute_unprepared(sql).await.unwrap_err().to_string()
}

#[tokio::test]
async fn m0140_native_vcs_requests_adds_guarded_request_revision_tables() {
    let (_target, db, _lease) = isolated_database().await;
    let before = migrations::Migrator::migrations()
        .iter()
        .position(|m| m.name() == "m0140_native_vcs_requests")
        .unwrap();
    migrations::Migrator::up(db.as_ref(), Some(before as u32))
        .await
        .unwrap();
    let tables = "SELECT count(*) AS present FROM pg_tables
         WHERE schemaname = current_schema()
           AND tablename IN ('scope_vcs_request_revisions', 'scope_vcs_request_objects')";
    let present = |db: Arc<DatabaseConnection>| async move {
        db.query_one_raw(Statement::from_string(DatabaseBackend::Postgres, tables))
            .await
            .unwrap()
            .unwrap()
            .try_get::<i64>("", "present")
            .unwrap()
    };
    assert_eq!(present(db.clone()).await, 0);

    migrations::Migrator::up(db.as_ref(), None).await.unwrap();
    assert_eq!(present(db.clone()).await, 2);
    let revision = |head: &str| {
        format!(
            "INSERT INTO scope_vcs_request_revisions (
                revision_id, repo_id, request_id, head_oid, base_zone_seqs_json, ops_json,
                created_at_unix
             ) VALUES ('rev', 'owner/repo', 'req', '{head}', '{{}}', '{{}}', 1)"
        )
    };
    assert!(
        failure(&db, &revision("short"))
            .await
            .contains("check constraint")
    );
    assert!(
        failure(&db, &revision(&"a".repeat(40)))
            .await
            .contains("foreign key constraint")
    );
    let object = |id: &str| {
        format!(
            "INSERT INTO scope_vcs_request_objects (revision_id, repo_id, zone_id, object_id)
             VALUES ('rev', 'owner/repo', 'public', '{id}')"
        )
    };
    assert!(
        failure(&db, &object("short"))
            .await
            .contains("check constraint")
    );
    assert!(
        failure(&db, &object(&"b".repeat(64)))
            .await
            .contains("foreign key constraint")
    );
    let indexes = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT count(*) AS present FROM pg_indexes
             WHERE schemaname = current_schema()
               AND indexname IN (
                 'scope_vcs_request_revisions_request_idx',
                 'scope_vcs_request_objects_object_idx'
               )",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<i64>("", "present")
        .unwrap();
    assert_eq!(indexes, 2);
}
