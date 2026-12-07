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
    "scope_vcs_zone_manifests",
    "scope_vcs_delta_log",
    "scope_vcs_path_versions",
    "scope_vcs_slabs",
    "scope_vcs_objects",
    "scope_vcs_upload_tickets",
];

#[tokio::test]
async fn m0137_native_vcs_zone_store_is_additive_checked_and_retains_slab_ledger_on_delete() {
    let (_target, db, _lease) = isolated_database().await;
    let before = migrations::Migrator::migrations()
        .iter()
        .position(|migration| migration.name() == "m0137_native_vcs_zone_store")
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
        "INSERT INTO scope_vcs_zone_frontiers VALUES ('owner/repo', 'public', 1, 'c', 1,
            'digest', 1);
         INSERT INTO scope_vcs_zone_manifests VALUES ('owner/repo', 'public', repeat('m', 64),
            '\\x00', 1);
         INSERT INTO scope_vcs_delta_log VALUES ('owner/repo', 'public', 1, 1, 'c', 0, 'owner',
            'msg', 1, '[]');
         INSERT INTO scope_vcs_path_versions VALUES ('owner/repo', 'public', '/a', 1, 0, 'o', 1,
            FALSE, TRUE);
         INSERT INTO scope_vcs_slabs VALUES ('owner/repo', 'repoi_native', 'public', 's', 'key',
            1, 1, 1, 10, 1);
         INSERT INTO scope_vcs_objects VALUES ('owner/repo', 'public', 'o', 'slab', 's', NULL, 1);
         INSERT INTO scope_vcs_upload_tickets VALUES ('t', 'owner/repo', 'public', 'owner',
            'repoi_native', 'digest', '{}', 10);",
    )
    .await
    .unwrap();
    for invalid in [
        "INSERT INTO scope_vcs_slabs VALUES ('owner/repo', 'repoi_native', 'public', 's2', 'key',
            0, 1, 1, 10, 1)",
        "INSERT INTO scope_vcs_slabs VALUES ('owner/repo', ' ', 'public', 's3', 'key', 1, 1, 1,
            10, 1)",
        "INSERT INTO scope_vcs_objects VALUES ('owner/repo', 'public', 'o2', 'remote', NULL,
            '\\x00', 1)",
        "INSERT INTO scope_vcs_objects VALUES ('owner/repo', 'public', 'o3', 'inline', NULL,
            NULL, 1)",
        "INSERT INTO scope_vcs_objects VALUES ('owner/repo', 'public', 'o4', 'slab', NULL,
            NULL, 1)",
        "INSERT INTO scope_vcs_delta_log VALUES ('owner/repo', 'public', 3, 1, 'c', 1, 'owner',
            'msg', 1, '[]')",
        "INSERT INTO scope_vcs_delta_log VALUES ('missing/repo', 'public', 1, 1, 'c', 0, 'owner',
            'msg', 1, '[]')",
        "INSERT INTO scope_vcs_objects VALUES ('owner/repo', 'public', 'o5', 'slab', 'absent',
            NULL, 1)",
        "INSERT INTO scope_vcs_zone_manifests VALUES ('owner/repo', 'private', repeat('m', 64),
            '\\x00', 1)",
        "INSERT INTO scope_vcs_path_versions VALUES ('owner/repo', 'public', '/a', 2, 0, 'o', 1,
            FALSE, TRUE)",
        "INSERT INTO scope_vcs_path_versions VALUES ('owner/repo', 'public', '/b', 1, 9, 'o', 1,
            FALSE, TRUE)",
        "INSERT INTO scope_vcs_path_versions VALUES ('owner/repo', 'public', '/c', 1, 0, 'o', 1,
            TRUE, TRUE)",
        "INSERT INTO scope_vcs_path_versions VALUES ('owner/repo', 'public', '/d', 1, NULL, 'o',
            1, FALSE, TRUE)",
        "INSERT INTO scope_vcs_path_versions VALUES ('owner/repo', 'public', '/e', 1, 0, 'o',
            NULL, FALSE, TRUE)",
        "INSERT INTO scope_vcs_upload_tickets VALUES ('t2', 'owner/repo', 'public', 'owner',
            NULL, 'digest', '{}', 10)",
        "DELETE FROM scope_vcs_slabs WHERE slab_id = 's'",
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
        let retained = i64::from(table == "scope_vcs_slabs");
        assert_eq!(count(&db, table).await, retained, "{table}");
    }
    let slab = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT incarnation_id, object_key FROM scope_vcs_slabs".to_string(),
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            slab.try_get::<String>("", "incarnation_id").unwrap(),
            slab.try_get::<String>("", "object_key").unwrap(),
        ),
        ("repoi_native".to_string(), "key".to_string())
    );
}
