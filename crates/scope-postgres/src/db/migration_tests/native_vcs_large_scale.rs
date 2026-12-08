use super::*;
use scope_vcs::{ZoneManifest, blob_id};

async fn scalar<T: sea_orm::TryGetable>(
    db: &sea_orm::DatabaseConnection,
    sql: &str,
    col: &str,
) -> T {
    db.query_one_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        sql.to_string(),
    ))
    .await
    .unwrap()
    .unwrap()
    .try_get("", col)
    .unwrap()
}

#[tokio::test]
async fn m0139_native_vcs_large_scale_backfills_manifest_counts_and_checks_layouts() {
    let (_target, db, _lease) = isolated_database().await;
    let before = migrations::Migrator::migrations()
        .iter()
        .position(|m| m.name() == "m0139_native_vcs_large_scale")
        .unwrap();
    migrations::Migrator::up(db.as_ref(), Some(before as u32))
        .await
        .unwrap();
    let manifest = ZoneManifest::from_entries(
        (0..300)
            .map(|i| scope_vcs::ZoneEntry {
                path: scope_domain::policy::ScopePath::parse(format!("/f{i:03}")).unwrap(),
                mode: scope_vcs::FileMode::Regular,
                object_id: blob_id(&[i as u8]),
                size_bytes: 1,
            })
            .collect(),
    )
    .unwrap()
    .encode_canonical();
    db.execute_unprepared(&format!(
        "INSERT INTO scope_users (id, handle, email, email_verified)
            VALUES ('owner', 'owner', 'owner@example.test', TRUE);
         INSERT INTO scope_repositories (
            id, owner_handle, name, owner_user_id, publication_state, change_version,
            content_version, repo_config, policy, incarnation_id
         ) VALUES ('owner/repo', 'owner', 'repo', 'owner', 'Ready', 1, 1, '{{}}', '{{}}',
            'repoi_native');
         INSERT INTO scope_vcs_zone_frontiers (repo_id, zone_id, head_seq, updated_at_unix)
            VALUES ('owner/repo', 'public', 1, 1);
         INSERT INTO scope_vcs_zone_manifests VALUES ('owner/repo', 'public', '{}', '\\x{}', 1);",
        "a".repeat(64),
        hex::encode(&manifest),
    ))
    .await
    .unwrap();

    migrations::Migrator::up(db.as_ref(), None).await.unwrap();

    assert_eq!(
        scalar::<String>(
            db.as_ref(),
            "SELECT layout FROM scope_vcs_zone_manifests",
            "layout"
        )
        .await,
        "whole"
    );
    assert_eq!(
        scalar::<i64>(
            db.as_ref(),
            "SELECT entry_count FROM scope_vcs_zone_manifests",
            "entry_count"
        )
        .await,
        300
    );
    db.execute_unprepared(&format!(
        "INSERT INTO scope_vcs_manifest_chunks VALUES ('owner/repo', 'public', '', '{}', 1, '\\x00', 1);
         INSERT INTO scope_vcs_pending_slabs VALUES ('vcs/slabs/v1/a.slab', 'owner/repo', 'repoi_native', 'public', 'a', 1);",
        "b".repeat(64)
    ))
    .await
    .unwrap();
    for invalid in [
        "UPDATE scope_vcs_zone_manifests SET layout = 'chunked'",
        "UPDATE scope_vcs_zone_manifests SET layout = 'sharded'",
        "UPDATE scope_vcs_zone_manifests SET entry_count = -1",
        "UPDATE scope_vcs_manifest_chunks SET chunk_id = 'short'",
        "INSERT INTO scope_vcs_manifest_chunks VALUES ('owner/repo', 'private', '', 'cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc', 1, '\\x00', 1)",
        "INSERT INTO scope_vcs_pending_slabs VALUES ('k', ' ', 'i', 'public', 'a', 1)",
        "INSERT INTO scope_vcs_pending_slabs VALUES ('k', 'r', 'i', 'public', 'a', -1)",
        "INSERT INTO scope_vcs_pending_slabs VALUES (' ', 'r', 'i', 'public', 'a', 1)",
    ] {
        assert!(db.execute_unprepared(invalid).await.is_err(), "{invalid}");
    }
    assert!(
        !scalar::<bool>(
            db.as_ref(),
            "SELECT reclaiming FROM scope_vcs_pending_slabs",
            "reclaiming"
        )
        .await
    );
    assert_eq!(
        scalar::<i64>(
            db.as_ref(),
            "SELECT count(*) AS n FROM pg_indexes WHERE tablename = 'scope_vcs_path_versions'
              AND indexname IN ('scope_vcs_path_versions_object_idx', 'scope_vcs_path_versions_prunable_idx')",
            "n",
        )
        .await,
        2
    );
    db.execute_unprepared(
        "UPDATE scope_vcs_zone_manifests SET layout = 'chunked', manifest_bytes = NULL;
         DELETE FROM scope_vcs_zone_frontiers;",
    )
    .await
    .unwrap();
    assert_eq!(
        scalar::<i64>(
            db.as_ref(),
            "SELECT count(*) AS n FROM scope_vcs_manifest_chunks",
            "n"
        )
        .await,
        0
    );
}
