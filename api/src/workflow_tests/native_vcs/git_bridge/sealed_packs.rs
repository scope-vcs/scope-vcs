use super::*;
use std::time::Duration;

async fn without_storage(state: &AppState) -> ViewRepo {
    let mut state = state.clone();
    state.object_backend = Arc::new(scope_storage::MemoryBackend::default());
    state.slab_reads = Arc::new(crate::vcs::SlabReads::new(false));
    ViewRepo::serve(Native::of(state)).await
}

fn files_on_disk(state: &AppState) -> Vec<PathBuf> {
    fn walk(dir: &std::path::Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => walk(&entry.path(), found),
                _ => found.push(entry.path()),
            }
        }
    }
    let mut found = Vec::new();
    walk(&state.data_dir.join(crate::vcs::GIT_EXPORT_DIR), &mut found);
    found
}

fn readable_packs(state: &AppState) -> usize {
    files_on_disk(state)
        .iter()
        .filter(|path| std::fs::read(path).is_ok_and(|bytes| bytes.starts_with(b"PACK")))
        .count()
}

async fn wait_until(ready: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !ready() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn idle_packs_stay_only_encrypted_and_serve_the_view_and_rules_they_were_made_for() {
    let bridge = ViewRepo::serve(native().await).await;
    let (owner, member) = (owner(), member());
    bridge.native.seed_main().await;
    let asset = slabs::large(300 * 1024, 5);
    bridge
        .native
        .push_files("private", &owner, &[("/asset", &asset)])
        .await;
    bridge.clone_ok("private", Some(&owner), "warm").await;
    let state = bridge.state();
    let seal = || state.blob_packs.expire(Duration::ZERO, Duration::MAX);
    wait_until(|| readable_packs(state) == 1).await;
    assert!(seal().await);
    assert_eq!(readable_packs(state), 0);

    let idle = without_storage(state).await;
    tokio::join!(
        idle.clone_ok("private", Some(&owner), "one"),
        idle.clone_ok("private", Some(&owner), "two"),
    );
    for restored in ["one", "two"] {
        idle.ok(restored, None, &["fsck", "--full", "--strict"])
            .await;
        let checked_out = std::fs::read(idle.dir(restored).join("asset")).unwrap();
        assert_eq!(checked_out, asset);
    }
    wait_until(|| readable_packs(state) == 1).await;

    assert!(seal().await);
    let other_view = idle.clone("public", Some(&member), "public").await;
    assert!(!other_view.status.success(), "{}", text(&other_view));
    bridge
        .native
        .set_rules(&[("/secret/**", "private"), ("/asset", "private")])
        .await;
    let new_rules = idle.clone("private", Some(&owner), "ruled").await;
    assert!(!new_rules.status.success(), "{}", text(&new_rules));

    bridge.clone_ok("private", Some(&owner), "again").await;
    assert!(seal().await);
    state.blob_packs.forget_deleted(&state.metadata).await;
    assert!(!files_on_disk(state).is_empty());
    bridge
        .native
        .app
        .delete("/v1/repos/owner/repo", &owner)
        .expect_status(StatusCode::OK)
        .await;
    state.blob_packs.forget_deleted(&state.metadata).await;
    wait_until(|| files_on_disk(state).is_empty()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn damaged_idle_packs_are_rebuilt_and_never_served() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    bridge.native.seed_main().await;
    let asset = slabs::large(300 * 1024, 5);
    bridge
        .native
        .push_files("private", &owner, &[("/asset", &asset)])
        .await;
    let state = bridge.state();
    let idle = without_storage(state).await;
    for truncated in [false, true] {
        bridge.clone_ok("private", Some(&owner), "warm").await;
        wait_until(|| readable_packs(state) == 1).await;
        assert!(state.blob_packs.expire(Duration::ZERO, Duration::MAX).await);
        for path in files_on_disk(state) {
            let mut bytes = std::fs::read(&path).unwrap();
            let last = bytes.len() - 1;
            bytes[last] ^= 1;
            bytes.truncate(if truncated { last } else { last + 1 });
            std::fs::write(&path, bytes).unwrap();
        }
        let refused = idle.clone("private", Some(&owner), "refused").await;
        assert!(!refused.status.success(), "{}", text(&refused));
        std::fs::remove_dir_all(bridge.dir("warm")).unwrap();
        bridge.clone_ok("private", Some(&owner), "warm").await;
        bridge
            .ok("warm", None, &["fsck", "--full", "--strict"])
            .await;
        std::fs::remove_dir_all(bridge.dir("warm")).unwrap();
    }
}
