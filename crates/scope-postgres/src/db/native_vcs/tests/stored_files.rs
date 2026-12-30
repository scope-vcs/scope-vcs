use super::*;
use crate::db::{
    connection::{PING_AFTER_IDLE, connect_writer_database},
    requests::tests::postgres_store,
    sql::PgConnExt,
    start_public_request,
};
use std::sync::Arc;

async fn stored_path_pages_read(conn: &impl ConnectionTrait) -> i64 {
    conn.pg_scalar::<i64>(
        "SELECT pg_stat_get_blocks_fetched(paths) + pg_stat_get_xact_blocks_fetched(paths)
         FROM (SELECT 'scope_vcs_path_versions'::regclass AS paths) counted",
        [],
    )
    .await
    .unwrap()
    .unwrap()
}

#[tokio::test]
async fn native_vcs_reads_stored_paths_once_per_file_when_statistics_miss_the_repository() {
    const FILES: usize = 1_000;
    let mut store = store_with_repo().await;
    let observer = Arc::clone(&store.db);
    let schema = observer
        .pg_scalar::<String>("SELECT current_schema()", [])
        .await
        .unwrap()
        .unwrap();
    let options = observer.get_postgres_connection_pool().connect_options();
    let options = (*options).clone().options([("search_path", schema)]);
    let one_connection = connect_writer_database(options, 1, PING_AFTER_IDLE);
    store.db = Arc::new(one_connection.await.unwrap());
    let vcs = store.native_vcs();
    analyze_only_another_repository(&store.db).await;
    let paths = (0..FILES)
        .map(|n| format!("/src/d{}/f{n}.rs", n % 20))
        .collect::<Vec<_>>();
    let upserts = paths.iter().map(|raw| upsert(raw, raw.as_bytes()));
    vcs.commit(commit(
        vec![zone_commit("public", 0, upserts.collect())],
        Vec::new(),
    ))
    .await
    .unwrap();
    let public = zone("public");
    let limit = (FILES * 3) as i64;
    let dated = paths
        .iter()
        .map(|raw| (public.clone(), 1, path(raw)))
        .collect::<Vec<_>>();
    let before = stored_path_pages_read(store.db.as_ref()).await;
    assert_eq!(vcs.paths_at(REPO, &dated).await.unwrap().len(), FILES);
    let looked_up = stored_path_pages_read(store.db.as_ref()).await - before;
    assert!(
        (1..limit).contains(&looked_up),
        "looking up dated paths read {looked_up} pages"
    );
    store
        .db
        .execute_unprepared(
            "INSERT INTO scope_vcs_slabs (repo_id, incarnation_id, zone_id, slab_id, object_key,
                 min_seq, max_seq, compressed_bytes, created_at_unix)
             SELECT DISTINCT repo_id, 'repoi_native', zone_id, left(object_id, 2), left(object_id, 2),
                 1, 1, 1, 1
             FROM scope_vcs_objects WHERE repo_id = 'owner/repo';
             UPDATE scope_vcs_objects
             SET storage_kind = 'slab', inline_bytes = NULL, slab_id = left(object_id, 2)
             WHERE repo_id = 'owner/repo';
             INSERT INTO scope_vcs_slabs (repo_id, incarnation_id, zone_id, slab_id, object_key,
                 min_seq, max_seq, compressed_bytes, created_at_unix)
             VALUES ('owner/repo', 'repoi_native', 'public', 'hidden', 'hidden', 1, 1, 1, 1);
             INSERT INTO scope_vcs_objects
                 (repo_id, zone_id, object_id, storage_kind, slab_id, size_bytes)
             VALUES ('owner/repo', 'public', repeat('a', 64), 'slab', 'hidden', 1);
             INSERT INTO scope_vcs_path_versions
                 (repo_id, zone_id, path, zone_seq, mode, object_id, size_bytes, deleted, is_latest)
             VALUES ('owner/repo', 'private', '/moved', 1, 0, repeat('a', 64), 1, FALSE, TRUE)",
        )
        .await
        .unwrap();
    let before = stored_path_pages_read(store.db.as_ref()).await;
    let slabs = vcs
        .published_slabs(REPO, INCARNATION, std::slice::from_ref(&public), None)
        .await
        .unwrap();
    assert!(slabs.iter().all(|slab| slab.slab_id != "hidden"));
    let hidden = vcs.slab_object_ids(REPO, &public, "hidden", INCARNATION);
    assert!(hidden.await.unwrap().is_empty());
    let mut listed = 0;
    for slab in slabs {
        let ids = vcs.slab_object_ids(REPO, &public, &slab.slab_id, INCARNATION);
        listed += ids.await.unwrap().len();
    }
    assert_eq!(listed, FILES);
    let checked = stored_path_pages_read(store.db.as_ref()).await - before;
    assert!(
        (1..FILES as i64 * 6).contains(&checked),
        "listing slabs and their files read {checked} pages"
    );
    let tx = store.db.begin().await.unwrap();
    let wanted = paths.iter().map(|raw| path(raw)).collect::<Vec<_>>();
    let before = stored_path_pages_read(&tx).await;
    let states = retention::path_states(&tx, REPO, &public, &wanted, 1)
        .await
        .unwrap();
    assert_eq!(states.len(), FILES);
    let looked_up = stored_path_pages_read(&tx).await - before;
    assert!(
        (1..limit).contains(&looked_up),
        "looking up read {looked_up} pages"
    );
    tx.execute_unprepared(
        "DELETE FROM scope_vcs_path_versions WHERE repo_id = 'owner/repo' AND path < '/src/d5'",
    )
    .await
    .unwrap();
    let before = stored_path_pages_read(&tx).await;
    let ids = paths
        .iter()
        .map(|raw| blob_id(raw.as_bytes()).to_hex())
        .collect();
    let dropped = rebuild::drop_unreferenced_objects(&tx, (REPO, &public), ids, false)
        .await
        .unwrap();
    assert_eq!(dropped, 750);
    let checked = stored_path_pages_read(&tx).await - before;
    assert!(
        (1..limit).contains(&checked),
        "dropping read {checked} pages"
    );
}

#[tokio::test]
async fn native_vcs_drops_exactly_the_files_no_path_version_or_request_needs() {
    const LATEST: &str = "a";
    const OLDER: &str = "b";
    const UNUSED: &str = "c";
    const IN_OPEN_REQUEST: &str = "d";
    const IN_CLOSED_REQUEST: &str = "e";
    const IN_MERGED_REQUEST: &str = "f";
    const NOT_ASKED: &str = "1";
    const NOT_STORED: &str = "2";
    let store = postgres_store();
    start_public_request(&store).await;
    let tx = store.db.begin().await.unwrap();
    tx.execute_unprepared(&format!(
        r#"INSERT INTO scope_repositories
           SELECT copy.* FROM scope_repositories original, LATERAL jsonb_populate_record(original,
               '{{"id": "owner/other", "name": "other", "incarnation_id": "repoi_other"}}') copy;
           INSERT INTO scope_requests
           SELECT copy.* FROM scope_requests original, (VALUES
               ('closed', '{{"closed_at_unix": 8, "closed_by_user_id": "user_owner"}}'::jsonb),
               ('merged', '{{"merged_at_unix": 8, "merged_by_user_id": "user_owner",
                             "merged_head_oid": "head", "merged_main_oid": "main"}}')
           ) ended(id, ending), LATERAL jsonb_populate_record(original, ending
               || '{{"submitted_at_unix": 8, "updated_at_unix": 8}}'
               || jsonb_build_object('id', ended.id, 'name', ended.id)) copy;
           INSERT INTO scope_request_revisions (id, request_id, position, old_head_oid, new_head_oid,
               created_at_unix, main_ancestor_oid, rewrote_history, base_kind, review_base_oid, base_version)
           SELECT 'revision_' || id, id, 1, 'base', 'head', 3, 'base', FALSE, 'Main', 'base', 1
           FROM scope_requests;
           INSERT INTO scope_vcs_request_revisions
               (revision_id, repo_id, request_id, head_oid, base_zone_seqs_json, ops_json, created_at_unix)
           SELECT id, 'owner/repo', request_id, repeat('0', 40), '{{}}', '{{}}', 1
           FROM scope_request_revisions;
           INSERT INTO scope_vcs_request_objects (revision_id, repo_id, zone_id, object_id)
           SELECT revision_id, 'owner/repo', 'public', repeat(CASE request_id
               WHEN 'closed' THEN '{IN_CLOSED_REQUEST}' WHEN 'merged' THEN '{IN_MERGED_REQUEST}'
               ELSE '{IN_OPEN_REQUEST}' END, 64)
           FROM scope_vcs_request_revisions;
           INSERT INTO scope_vcs_request_objects (revision_id, repo_id, zone_id, object_id)
           SELECT revision_id, place.repo_id, zone_id, repeat('{UNUSED}', 64)
           FROM scope_vcs_request_revisions revision,
                (VALUES ('owner/repo', 'private'), ('owner/other', 'public')) place(repo_id, zone_id)
           WHERE request_id = 'closed';
           INSERT INTO scope_vcs_objects
               (repo_id, zone_id, object_id, storage_kind, inline_bytes, size_bytes)
           SELECT repo_id, zone_id, repeat(content, 64), 'inline', '', 0
           FROM (VALUES ('owner/repo', 'public'), ('owner/repo', 'private'), ('owner/other', 'public'))
                    place(repo_id, zone_id),
                unnest('{{{LATEST},{OLDER},{UNUSED},{IN_OPEN_REQUEST},{IN_CLOSED_REQUEST},
                          {IN_MERGED_REQUEST},{NOT_ASKED}}}'::text[]) content;
           INSERT INTO scope_vcs_path_versions
               (repo_id, zone_id, path, zone_seq, mode, object_id, size_bytes, deleted, is_latest)
           VALUES ('owner/repo', 'public', '/kept', 1, 0, repeat('{OLDER}', 64), 0, FALSE, FALSE),
               ('owner/repo', 'public', '/kept', 2, 0, repeat('{LATEST}', 64), 0, FALSE, TRUE),
               ('owner/repo', 'public', '/gone', 2, NULL, NULL, NULL, TRUE, TRUE),
               ('owner/repo', 'private', '/moved', 1, 0, repeat('{UNUSED}', 64), 0, FALSE, TRUE),
               ('owner/other', 'public', '/same', 1, 0, repeat('{UNUSED}', 64), 0, FALSE, TRUE);"#
    ))
    .await
    .unwrap();
    let asked = [
        LATEST,
        LATEST,
        OLDER,
        UNUSED,
        IN_OPEN_REQUEST,
        IN_CLOSED_REQUEST,
        IN_MERGED_REQUEST,
        NOT_STORED,
        UNUSED,
    ]
    .map(|content| content.repeat(64))
    .to_vec();
    let everything = "1abcdef";
    for (keep_requested, dropped, left, pins) in
        [(true, 1, "1abdef", "ccdef"), (false, 3, "1ab", "cc")]
    {
        let public = zone("public");
        let count =
            rebuild::drop_unreferenced_objects(&tx, (REPO, &public), asked.clone(), keep_requested)
                .await
                .unwrap();
        let rows = tx
            .pg_one(
                "SELECT (SELECT string_agg(left(object_id, 1), '' ORDER BY object_id COLLATE \"C\")
                         FROM scope_vcs_objects WHERE repo_id = 'owner/repo' AND zone_id = 'public') AS public,
                        (SELECT string_agg(left(object_id, 1), '' ORDER BY object_id COLLATE \"C\")
                         FROM scope_vcs_objects WHERE repo_id = 'owner/repo' AND zone_id = 'private') AS private,
                        (SELECT string_agg(left(object_id, 1), '' ORDER BY object_id COLLATE \"C\")
                         FROM scope_vcs_objects WHERE repo_id = 'owner/other') AS other,
                        (SELECT coalesce(string_agg(left(object_id, 1), '' ORDER BY object_id COLLATE \"C\"), '')
                         FROM scope_vcs_request_objects) AS pins",
                [],
            )
            .await
            .unwrap()
            .unwrap();
        let stored = ["public", "private", "other", "pins"]
            .map(|place| rows.try_get::<String>("", place).unwrap());
        assert_eq!(stored, [left, everything, everything, pins]);
        assert_eq!(count, dropped);
    }
}
