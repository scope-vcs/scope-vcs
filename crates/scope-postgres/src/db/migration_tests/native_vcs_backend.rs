use super::*;

#[tokio::test]
async fn m0138_native_vcs_backend_defaults_existing_repositories_to_git_and_checks_values() {
    let (_target, db, _lease) = isolated_database().await;
    let before = migrations::Migrator::migrations()
        .iter()
        .position(|migration| migration.name() == "m0138_native_vcs_backend")
        .unwrap();
    migrations::Migrator::up(db.as_ref(), Some(before as u32))
        .await
        .unwrap();
    db.execute_unprepared(
        "INSERT INTO scope_users (id, handle, email, email_verified)
            VALUES ('owner', 'owner', 'owner@example.test', TRUE);
         INSERT INTO scope_repositories (
            id, owner_handle, name, owner_user_id, publication_state, change_version,
            content_version, repo_config, policy, incarnation_id
         ) VALUES ('owner/repo', 'owner', 'repo', 'owner', 'Ready', 1, 1, '{}', '{}',
            'repoi_native');
         INSERT INTO scope_vcs_zone_frontiers VALUES ('owner/repo', 'public', 2, 'c', 1,
            'digest', 1);",
    )
    .await
    .unwrap();

    migrations::Migrator::up(db.as_ref(), None).await.unwrap();

    let row = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT repo.vcs_backend, frontier.history_floor_seq
             FROM scope_repositories repo
             JOIN scope_vcs_zone_frontiers frontier ON frontier.repo_id = repo.id"
                .to_string(),
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get::<String>("", "vcs_backend").unwrap(), "git");
    assert_eq!(row.try_get::<i64>("", "history_floor_seq").unwrap(), 0);
    db.execute_unprepared(
        "UPDATE scope_repositories SET vcs_backend = 'native';
         UPDATE scope_vcs_zone_frontiers SET history_floor_seq = 2;",
    )
    .await
    .unwrap();
    for invalid in [
        "UPDATE scope_repositories SET vcs_backend = 'svn'",
        "UPDATE scope_vcs_zone_frontiers SET history_floor_seq = 3",
        "UPDATE scope_vcs_zone_frontiers SET history_floor_seq = -1",
    ] {
        assert!(db.execute_unprepared(invalid).await.is_err(), "{invalid}");
    }
}
