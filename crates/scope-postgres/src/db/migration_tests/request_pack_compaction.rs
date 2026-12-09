use super::*;

async fn job_generations(db: &DatabaseConnection) -> Vec<(String, i64)> {
    db.query_all_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT repo_id, generation FROM scope_git_compaction_jobs ORDER BY repo_id",
    ))
    .await
    .unwrap()
    .into_iter()
    .map(|row| {
        (
            row.try_get::<String>("", "repo_id").unwrap(),
            row.try_get::<i64>("", "generation").unwrap(),
        )
    })
    .collect()
}

#[tokio::test]
async fn request_packs_take_dependency_and_revision_positions_and_long_chains_enqueue_compaction() {
    let (_target, db, _lease) = isolated_database().await;
    let previous_count = migrations::Migrator::migrations()
        .iter()
        .position(|migration| migration.name() == "m0130_request_pack_compaction")
        .unwrap();
    migrations::Migrator::up(db.as_ref(), Some(previous_count as u32))
        .await
        .unwrap();
    db.execute_unprepared(
        r#"
        INSERT INTO scope_users (id, handle, email, email_verified)
        VALUES ('pool-owner', 'pool-owner', 'pool-owner@example.test', TRUE);
        INSERT INTO scope_repositories (
            id, owner_handle, name, owner_user_id, publication_state,
            change_version, content_version, repo_config, policy, incarnation_id
        ) VALUES
            ('pool-owner/repo', 'pool-owner', 'repo', 'pool-owner', 'Ready', 3, 3, '{}',
             '{"default":"private","rules":[]}', 'repoi_request_pack_compaction'),
            ('pool-owner/long', 'pool-owner', 'long', 'pool-owner', 'Ready', 3, 3, '{}',
             '{"default":"private","rules":[]}', 'repoi_request_pack_compaction_long');
        INSERT INTO scope_requests (
            id, repo_id, name, author_user_id, author_role, audience,
            base_kind, review_base_oid, base_version, stack_status, stack_depth,
            main_ancestor_oid, head_oid, title, description_markdown, activity_version,
            submitted_at_unix, closed_at_unix, created_at_unix, updated_at_unix
        ) VALUES
            ('req_a', 'pool-owner/repo', 'a', 'pool-owner', 'Owner', 'private',
             'Main', repeat('b', 40), 1, 'main', 1, repeat('b', 40), repeat('d', 40),
             'a', '', 1, NULL, NULL, 1, 1),
            ('req_b', 'pool-owner/repo', 'b', 'pool-owner', 'Owner', 'private',
             'Main', repeat('b', 40), 1, 'main', 1, repeat('b', 40), repeat('e', 40),
             'b', '', 1, NULL, NULL, 1, 1),
            ('req_closed', 'pool-owner/repo', 'closed', 'pool-owner', 'Owner', 'private',
             'Main', repeat('b', 40), 1, 'main', 1, repeat('b', 40), repeat('f', 40),
             'closed', '', 1, 1, 1, 1, 1),
            ('req_long', 'pool-owner/long', 'long', 'pool-owner', 'Owner', 'private',
             'Main', repeat('b', 40), 1, 'main', 1, repeat('b', 40), repeat('c', 40),
             'long', '', 1, NULL, NULL, 1, 1);
        INSERT INTO scope_request_revisions (
            id, request_id, position, actor_user_id, old_head_oid, new_head_oid,
            main_ancestor_oid, base_kind, review_base_oid, base_version, rewrote_history,
            created_at_unix
        )
        SELECT 'rev_a_' || position, 'req_a', position, 'pool-owner', 'm', head,
               repeat('b', 40), 'Main', repeat('b', 40), 1, FALSE, 20
        FROM unnest(ARRAY['a1', 'a2', 'a3', 'a1', 's1']) WITH ORDINALITY AS heads(head, position);
        INSERT INTO scope_git_pool_packs (
            id, repo_id, request_id, head_oid, prerequisites, sealed_pack, created_at_unix,
            first_sequence, last_sequence
        ) VALUES
            ('a-rewind', 'pool-owner/repo', 'req_a', 'a1', ARRAY['a3'], '\x01', 20, NULL, NULL),
            ('a-side', 'pool-owner/repo', 'req_a', 's1', ARRAY['m'], '\x01', 20, NULL, NULL),
            ('b-third', 'pool-owner/repo', 'req_a', 'a3', ARRAY['a2'], '\x01', 20, NULL, NULL),
            ('c-second', 'pool-owner/repo', 'req_a', 'a2', ARRAY['a1'], '\x01', 20, NULL, NULL),
            ('d-first', 'pool-owner/repo', 'req_a', 'a1', ARRAY['m'], '\x01', 20, NULL, NULL),
            ('other', 'pool-owner/repo', 'req_b', 'b1', ARRAY['m'], '\x01', 5, NULL, NULL),
            ('main', 'pool-owner/repo', NULL, 'm', ARRAY[]::text[], '\x01', 1, 1, 1);
        INSERT INTO scope_git_pool_packs (
            id, repo_id, request_id, head_oid, prerequisites, sealed_pack, created_at_unix
        )
        SELECT chain.request_id || '-' || n, chain.repo_id, chain.request_id, 'h' || n,
               ARRAY['h' || (n - 1)], '\x01', 30
        FROM (VALUES ('pool-owner/repo', 'req_closed'), ('pool-owner/long', 'req_long'))
            AS chain(repo_id, request_id),
            generate_series(1, 9) AS n;
        INSERT INTO scope_git_compaction_jobs (
            repo_id, target_sequence, attempts, next_run_at_unix, created_at_unix, updated_at_unix
        ) VALUES ('pool-owner/repo', 7, 0, 1, 1, 1);
        "#,
    )
    .await
    .unwrap();

    migrate_through_native_gate_keeping_legacy_tables(&db).await;

    let rows = db
        .query_all_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT id, request_position, earlier_heads FROM scope_git_pool_packs
             WHERE request_id IS NULL OR request_id IN ('req_a', 'req_b')
             ORDER BY request_id NULLS FIRST, request_position",
        ))
        .await
        .unwrap()
        .into_iter()
        .map(|row| {
            (
                row.try_get::<String>("", "id").unwrap(),
                row.try_get::<Option<i64>>("", "request_position").unwrap(),
                row.try_get::<Vec<String>>("", "earlier_heads").unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rows,
        [
            ("main".to_string(), None, Vec::new()),
            ("d-first".to_string(), Some(1), Vec::new()),
            ("c-second".to_string(), Some(2), Vec::new()),
            ("b-third".to_string(), Some(3), Vec::new()),
            ("a-rewind".to_string(), Some(4), Vec::new()),
            ("a-side".to_string(), Some(5), Vec::new()),
            ("other".to_string(), Some(1), Vec::new()),
        ]
    );
    assert_eq!(
        job_generations(db.as_ref()).await,
        [
            ("pool-owner/long".to_string(), 1),
            ("pool-owner/repo".to_string(), 7),
        ]
    );

    for invalid in [
        "INSERT INTO scope_git_pool_packs (
            id, repo_id, request_id, head_oid, prerequisites, sealed_pack, created_at_unix,
            earlier_heads, request_position
        ) VALUES ('duplicate', 'pool-owner/repo', 'req_a', 'a4', ARRAY['a3'], '\\x01', 30,
            ARRAY[]::text[], 3)",
        "INSERT INTO scope_git_pool_packs (
            id, repo_id, request_id, head_oid, prerequisites, sealed_pack, created_at_unix,
            earlier_heads, request_position
        ) VALUES ('unpositioned', 'pool-owner/repo', 'req_a', 'a4', ARRAY['a3'], '\\x01', 30,
            ARRAY[]::text[], NULL)",
        "INSERT INTO scope_git_pool_packs (
            id, repo_id, head_oid, prerequisites, sealed_pack, created_at_unix,
            first_sequence, last_sequence, earlier_heads
        ) VALUES ('main-with-heads', 'pool-owner/repo', 'm2', ARRAY['m'], '\\x01', 30,
            2, 2, ARRAY['m'])",
    ] {
        assert!(db.execute_unprepared(invalid).await.is_err(), "{invalid}");
    }
}
