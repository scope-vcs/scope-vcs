use super::*;

const GRAPH_ROW: &str = r#"
    INSERT INTO scope_dependency_graphs (
        repo_id, view_id, view_manifest_hash, extractor_versions_key, incarnation_id,
        repo_version, head_oid, codec_version, graph_bytes, updated_at_unix
    ) VALUES ('owner/repo', 'full', 'manifest', 'js-ts=1', 'repoi_graphs', 1,
        repeat('a', 40), 1, '\x53434731'::bytea, 10)
"#;

async fn graph_count(db: &DatabaseConnection) -> i64 {
    db.query_one_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT count(*) AS count FROM scope_dependency_graphs",
    ))
    .await
    .unwrap()
    .unwrap()
    .try_get::<i64>("", "count")
    .unwrap()
}

#[tokio::test]
async fn m0132_dependency_graphs_are_keyed_by_manifest_and_cascade_with_their_repository() {
    let (_target, db, _lease) = isolated_database().await;
    let before_graphs = migrations::Migrator::migrations()
        .iter()
        .position(|migration| migration.name() == "m0132_dependency_graphs")
        .unwrap();
    migrations::Migrator::up(db.as_ref(), Some(before_graphs as u32))
        .await
        .unwrap();
    assert!(!relation_exists(&db, "scope_dependency_graphs").await);
    db.execute_unprepared(
        r#"
        INSERT INTO scope_users (id, handle, email, email_verified)
            VALUES ('owner', 'owner', 'owner@example.test', TRUE);
        INSERT INTO scope_repositories (
            id, owner_handle, name, owner_user_id, publication_state, change_version,
            content_version, repo_config, policy, incarnation_id
        ) VALUES ('owner/repo', 'owner', 'repo', 'owner', 'Ready', 1, 1, '{}', '{}',
            'repoi_graphs');
        "#,
    )
    .await
    .unwrap();

    migrations::Migrator::up(db.as_ref(), None).await.unwrap();

    assert!(relation_exists(&db, "idx_scope_dependency_graphs_repo_view_updated").await);
    db.execute_unprepared(GRAPH_ROW).await.unwrap();
    assert!(db.execute_unprepared(GRAPH_ROW).await.is_err());
    for invalid in [
        "INSERT INTO scope_dependency_graphs VALUES ('missing/repo', 'full', 'manifest',
            'js-ts=1', 'repoi_graphs', 1, repeat('a', 40), 1, '\\x00'::bytea, 10)",
        "INSERT INTO scope_dependency_graphs VALUES ('owner/repo', 'full', 'other',
            'js-ts=1', 'repoi_graphs', 1, repeat('a', 40), 0, '\\x00'::bytea, 10)",
        "INSERT INTO scope_dependency_graphs VALUES ('owner/repo', 'full', 'other',
            'js-ts=1', 'repoi_graphs', 1, repeat('a', 40), 1, NULL, 10)",
    ] {
        assert!(db.execute_unprepared(invalid).await.is_err(), "{invalid}");
    }
    assert_eq!(graph_count(&db).await, 1);

    db.execute_unprepared("DELETE FROM scope_repositories WHERE id = 'owner/repo'")
        .await
        .unwrap();
    assert_eq!(graph_count(&db).await, 0);
}
