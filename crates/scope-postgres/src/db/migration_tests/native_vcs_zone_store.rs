use super::*;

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

const TABLES: [&str; 7] = [
    "scope_vcs_zone_frontiers",
    "scope_vcs_delta_log",
    "scope_vcs_path_last_seq",
    "scope_vcs_slabs",
    "scope_vcs_objects",
    "scope_vcs_changes",
    "scope_vcs_upload_tickets",
];

#[tokio::test]
async fn m0136_native_vcs_zone_store_is_additive_checked_and_cascades_with_its_repository() {
    let (_target, db, _lease) = isolated_database().await;
    let before = migrations::Migrator::migrations()
        .iter()
        .position(|migration| migration.name() == "m0136_native_vcs_zone_store")
        .unwrap();
    migrations::Migrator::up(db.as_ref(), Some(before as u32))
        .await
        .unwrap();
    for table in TABLES {
        assert!(!relation_exists(&db, table).await, "{table}");
    }
    db.execute_unprepared(
        "INSERT INTO scope_users (id, handle, email, email_verified)
            VALUES ('owner', 'owner', 'owner@example.test', TRUE);
         INSERT INTO scope_repositories (
            id, owner_handle, name, owner_user_id, publication_state, change_version,
            content_version, repo_config, policy, incarnation_id
         ) VALUES ('owner/repo', 'owner', 'repo', 'owner', 'Ready', 1, 1, '{}', '{}',
            'repoi_native');",
    )
    .await
    .unwrap();

    migrations::Migrator::up(db.as_ref(), None).await.unwrap();

    db.execute_unprepared(
        "INSERT INTO scope_vcs_zone_frontiers VALUES ('owner/repo', 'public', 1, 'm', '\\x00', 1);
         INSERT INTO scope_vcs_delta_log VALUES ('owner/repo', 'public', 1, 'c', 0, 'owner',
            'msg', 1, '[]');
         INSERT INTO scope_vcs_path_last_seq VALUES ('owner/repo', 'public', '/a', 1, '100644',
            'o', 1, FALSE);
         INSERT INTO scope_vcs_slabs VALUES ('owner/repo', 'public', 's', 'key', 'published',
            1, 1, 10, 1);
         INSERT INTO scope_vcs_objects VALUES ('owner/repo', 'public', 'o', 'inline', NULL,
            '\\x00', 1, TRUE);
         INSERT INTO scope_vcs_changes VALUES ('owner/repo', 'c', NULL, 'owner', 'msg', 1,
            '{\"public\": 1}');
         INSERT INTO scope_vcs_upload_tickets VALUES ('t', 'owner/repo', 'public', 'owner',
            NULL, '{}', '[]', 10);",
    )
    .await
    .unwrap();
    for invalid in [
        "INSERT INTO scope_vcs_slabs VALUES ('owner/repo', 'public', 's2', 'key', 'shared',
            1, 1, 10, 1)",
        "INSERT INTO scope_vcs_objects VALUES ('owner/repo', 'public', 'o2', 'remote', NULL,
            '\\x00', 1, TRUE)",
        "INSERT INTO scope_vcs_objects VALUES ('owner/repo', 'public', 'o3', 'inline', NULL,
            NULL, 1, TRUE)",
        "INSERT INTO scope_vcs_objects VALUES ('owner/repo', 'public', 'o4', 'slab', NULL,
            NULL, 1, TRUE)",
        "INSERT INTO scope_vcs_delta_log VALUES ('owner/repo', 'public', 3, 'c', 1, 'owner',
            'msg', 1, '[]')",
        "INSERT INTO scope_vcs_delta_log VALUES ('missing/repo', 'public', 1, 'c', 0, 'owner',
            'msg', 1, '[]')",
    ] {
        assert!(db.execute_unprepared(invalid).await.is_err(), "{invalid}");
    }
    for table in TABLES {
        assert_eq!(count(&db, table).await, 1, "{table}");
    }

    db.execute_unprepared("DELETE FROM scope_repositories WHERE id = 'owner/repo'")
        .await
        .unwrap();
    for table in TABLES {
        assert_eq!(count(&db, table).await, 0, "{table}");
    }
}
