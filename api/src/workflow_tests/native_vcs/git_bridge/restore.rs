use super::*;
use crate::native_integrity::check;
use scope_vcs::slab_storage_key;
use std::time::Instant;

async fn postgres(state: &AppState, tool: &str, args: &[&str], backup: &std::path::Path) {
    let bin = match std::env::var_os("SCOPE_TEST_POSTGRES_BIN") {
        Some(dir) => PathBuf::from(dir),
        None => {
            let output = tokio::process::Command::new("pg_config")
                .arg("--bindir")
                .output()
                .await
                .unwrap();
            assert!(output.status.success());
            PathBuf::from(String::from_utf8(output.stdout).unwrap().trim())
        }
    };
    let executable = bin.join(tool);
    let output = tokio::process::Command::new(executable)
        .arg("--dbname")
        .arg(state.metadata.leased_test_database_url().unwrap())
        .args(args)
        .arg(backup)
        .output()
        .await
        .unwrap();
    assert!(output.status.success(), "{tool}: {}", text(&output));
}

async fn inspect(state: &AppState) -> scope_postgres::db::native_integrity::Report {
    check(
        &state.metadata.native_vcs(),
        TEST_REPO_ID,
        state.object_backend.as_ref(),
        |version| state.vcs_master_keys.get(version),
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_restore_isolated_drill() {
    let mut source = native().await;
    let big = slabs::large(300 * 1024, 5);
    source
        .push(
            "private",
            &owner(),
            &[
                upsert("/readme", b"old"),
                upsert("/secret/key", b"hidden"),
                upsert("/later", b"removed from public"),
            ],
            vec![
                upload(b"old"),
                upload(b"hidden"),
                upload(b"removed from public"),
            ],
        )
        .await;
    source
        .push(
            "private",
            &owner(),
            &[upsert("/big", &big)],
            vec![upload(&big)],
        )
        .await;
    let request = source
        .start_request_id(&owner(), "restore", "private")
        .await;
    source
        .revise_files(("private", &owner()), &request, &[("/readme", b"proposed")])
        .await;
    let original = source
        .open("private", &owner())
        .await
        .published_slabs
        .remove(0);
    let old_key = slab_storage_key(
        TEST_REPO_ID,
        &source.incarnation().await,
        &original.zone,
        &original.slab_id,
    );
    let old_bytes = source.state.test_object_backend.object(&old_key).unwrap();
    source.restart_with_writer("2");
    source
        .state
        .metadata
        .admin()
        .execute_for_tests(&format!(
            "INSERT INTO scope_vcs_slab_maintenance (repo_id, incarnation_id, target_key_version)
         SELECT id, incarnation_id, 2 FROM scope_repositories WHERE id = '{TEST_REPO_ID}'"
        ))
        .await
        .unwrap();
    crate::vcs::replacement::replace_one(&source.state)
        .await
        .unwrap();
    let rotated = crate::vcs::rotation::rotate_inline_page(
        &source.state,
        &mut scope_postgres::db::NativeRotationCursor::default(),
        1,
        1024,
    )
    .await
    .unwrap();
    assert_eq!(rotated, 1);
    for evict in [false, true] {
        if evict {
            source.approve_restore(1).await;
        }
        assert_eq!(
            crate::vcs::compaction::sweep_history(&source.state, archive::window(evict))
                .await
                .unwrap(),
            1
        );
    }
    let locations = source
        .state
        .metadata
        .native_vcs()
        .history_segments(TEST_REPO_ID, &zone("public"), 0, false)
        .await
        .unwrap();
    let archive_key = &locations[0].object_key;
    let archived = source
        .state
        .test_object_backend
        .object(archive_key)
        .unwrap();
    let keys = source.state.vcs_master_keys.clone();
    let changes = source.changes(&owner(), &request, "").await;
    let owner_view = source.open("private", &owner()).await;
    let member_view = source.open("public", &member()).await;
    let history = source.sync("private", &owner(), false).await;
    let slab = &owner_view.published_slabs[0];
    let key = slab_storage_key(
        TEST_REPO_ID,
        owner_view.incarnation_id.as_deref().unwrap(),
        &slab.zone,
        &slab.slab_id,
    );
    let dir = tempfile::tempdir().unwrap();
    let dump = dir.path().join("database.dump");
    let object = dir.path().join("slab");
    fs::write(
        &object,
        source.state.test_object_backend.object(&key).unwrap(),
    )
    .unwrap();
    postgres(
        &source.state,
        "pg_dump",
        &["--format=custom", "--file"],
        &dump,
    )
    .await;
    drop(source);

    let started = Instant::now();
    let mut state = AppState::test_state();
    cache_test_jwks(&state);
    postgres(
        &state,
        "pg_restore",
        &["--clean", "--if-exists", "--single-transaction"],
        &dump,
    )
    .await;
    let without_key = inspect(&state).await;
    assert!(
        without_key
            .unavailable
            .examples
            .iter()
            .any(|item| item.contains("archive") && item.contains("key 2")),
        "{without_key:?}"
    );
    state.vcs_master_keys = keys;
    let missing = inspect(&state).await;
    assert!(
        missing
            .missing
            .examples
            .iter()
            .any(|item| item.contains("archive")),
        "{missing:?}"
    );
    state
        .object_backend
        .put(archive_key, archived)
        .await
        .unwrap();
    assert!(!missing.verified());
    assert!(
        missing
            .missing
            .examples
            .iter()
            .any(|line| line.contains(&slab.slab_id)),
        "{missing:?}"
    );
    let bytes = fs::read(&object).unwrap();
    state
        .object_backend
        .put(&key, bytes.clone().into())
        .await
        .unwrap();
    state.object_backend.put(&old_key, old_bytes).await.unwrap();
    let report = inspect(&state).await;
    assert!(report.verified(), "{report:?}");
    assert_eq!(report.zones["public"].head, 2);
    assert_eq!(report.zones["public"].earliest_delta, Some(1));
    assert_eq!(report.request_pins, 1);
    assert_eq!(report.inline_by_key[&1], 3);
    assert_eq!(report.inline_by_key[&2], 1);
    assert_eq!(report.retired_by_key[&1], 1);
    assert_eq!(report.slabs_by_key[&2], 1);
    assert_eq!(report.archives_by_key[&2], 1);
    assert_eq!(report.slab_bytes, bytes.len() as u64);
    let restored = Native {
        app: router(state.clone()),
        state,
    };
    assert_eq!(restored.open("private", &owner()).await, owner_view);
    assert_eq!(
        restored
            .slab_objects("public", &member(), "public", &original.slab_id)
            .await,
        vec![slabs::frame(&big)]
    );
    assert_eq!(restored.open("public", &member()).await, member_view);
    let recovered = restored.sync("private", &owner(), false).await;
    let lost = history
        .deltas
        .values()
        .flatten()
        .map(|delta| delta.change_id)
        .collect::<std::collections::BTreeSet<_>>()
        .difference(
            &recovered
                .deltas
                .values()
                .flatten()
                .map(|delta| delta.change_id)
                .collect(),
        )
        .count();
    assert_eq!(lost, 0);
    assert_eq!(recovered.frontier, history.frontier);
    assert_eq!(recovered.change_id, history.change_id);
    assert_eq!(recovered.deltas, history.deltas);
    assert_eq!(restored.changes(&owner(), &request, "").await, changes);
    assert_eq!(
        restored
            .objects("public", &member(), vec![blob_id(&big)])
            .await,
        vec![slabs::frame(&big)]
    );
    let erased = restored
        .start_request_id(&owner(), "reclassified", "private")
        .await;
    restored
        .revise_files(
            ("private", &owner()),
            &erased,
            &[("/later", b"proposed reclassification")],
        )
        .await;
    restored
        .set_rules(&[("/secret/**", "private"), ("/later", "private")])
        .await;
    policy::assert_public_reads_hide(&restored, "/later", b"removed from public", None).await;
    let replayed = inspect(&restored.state).await;
    assert!(replayed.verified(), "{replayed:?}");
    assert_eq!(replayed.zones["public"].history_floor, 2);
    assert_eq!(replayed.invalidated_request_heads, 1);
    let bridge = GitBridge::start(restored).await;
    bridge.clone_ok("private", Some(&owner()), "full").await;
    bridge.clone_ok("public", Some(&member()), "limited").await;
    assert_eq!(bridge.read("full", "secret/key").as_deref(), Some("hidden"));
    assert_eq!(bridge.read("limited", "secret/key"), None);
    assert_eq!(
        bridge.read("full", "later").as_deref(),
        Some("removed from public")
    );
    let exported = bridge
        .ok("limited", None, &["rev-list", "--objects", "--all"])
        .await;
    assert!(
        !exported.contains("later") && !exported.contains("secret/key"),
        "{exported}"
    );
    assert_eq!(fs::read(bridge.dir("limited").join("big")).unwrap(), big);
    eprintln!(
        "Isolated restore and verification took {:?}, lost {lost} committed changes",
        started.elapsed()
    );

    let state = &bridge.native.state;
    state
        .metadata
        .admin()
        .execute_for_tests(
            "UPDATE scope_vcs_objects SET storage_kind = 'slab', inline_bytes = NULL,
            slab_id = (SELECT slab_id FROM scope_vcs_slabs WHERE zone_id = 'public')
         WHERE object_id IN (SELECT object_id FROM scope_vcs_request_objects);",
        )
        .await
        .unwrap();
    let misplaced = inspect(state).await;
    assert!(
        misplaced
            .missing
            .examples
            .iter()
            .any(|line| line.contains(&slab.slab_id)
                && line.contains(&blob_id(b"proposed").to_hex())),
        "{misplaced:?}"
    );
    let mut damaged = bytes;
    let index = damaged.len() / 2;
    damaged[index] ^= 1;
    state
        .object_backend
        .put(&key, damaged.into())
        .await
        .unwrap();
    state
        .metadata
        .admin()
        .execute_for_tests(
            "DELETE FROM scope_vcs_delta_log WHERE zone_id = 'public' AND zone_seq = 3;
         DELETE FROM scope_vcs_request_objects;
         UPDATE scope_vcs_objects SET inline_bytes = 'x' WHERE zone_id = 'private';",
        )
        .await
        .unwrap();
    let report = inspect(state).await;
    assert_eq!(report.zones["public"].gaps, vec![(3, 3)]);
    assert!(
        report
            .missing
            .examples
            .iter()
            .any(|line| line.contains(&blob_id(b"proposed").to_hex())),
        "{report:?}"
    );
    assert!(
        report
            .corrupt
            .examples
            .iter()
            .any(|line| line.contains(&slab.slab_id)),
        "{report:?}"
    );
    assert!(
        report
            .corrupt
            .examples
            .iter()
            .any(|line| line.contains(&blob_id(b"hidden").to_hex()))
    );
    assert!(
        report
            .unreferenced
            .examples
            .iter()
            .any(|line| line.contains(&blob_id(b"proposed").to_hex()))
    );
}

#[tokio::test]
async fn missing_pushed_head_fails_verification_even_without_pins() {
    let repo = native().await;
    let request = repo.start_request_id(&owner(), "lost", "private").await;
    assert!(inspect(&repo.state).await.verified());
    repo.revise_files(("private", &owner()), &request, &[("/readme", b"proposed")])
        .await;
    assert!(inspect(&repo.state).await.verified());
    repo.state
        .metadata
        .admin()
        .execute_for_tests("DELETE FROM scope_vcs_request_revisions")
        .await
        .unwrap();
    let report = inspect(&repo.state).await;
    assert!(!report.verified());
    assert!(
        report
            .missing
            .examples
            .iter()
            .any(|line| line.contains(&request)),
        "{report:?}"
    );
}

#[tokio::test]
async fn new_incarnation_ignores_old_slab_cleanup_and_keeps_the_default_writer_outside_the_pilot() {
    let mut repo = native().await;
    repo.restart_with_writer("2");
    repo.state.native_rollout = Arc::default();
    repo.app = router(repo.state.clone());
    repo.push_public("/new", b"current").await;
    repo.state.metadata.admin().execute_for_tests(&format!(
        "INSERT INTO scope_vcs_slabs
           (repo_id, incarnation_id, zone_id, slab_id, object_key, min_seq, max_seq, compressed_bytes, created_at_unix)
         VALUES ('{TEST_REPO_ID}', 'previous', 'public', repeat('a', 32), 'previous.slab', 1, 1, 1024, 1)"
    )).await.unwrap();
    let report = inspect(&repo.state).await;
    assert!(report.verified(), "{report:?}");
    assert!(report.slabs_by_key.is_empty());
    assert_eq!(report.previous_incarnation_slabs_by_key[&1], 1);
    assert_eq!(report.inline_by_key, BTreeMap::from([(1, 1)]));
}
