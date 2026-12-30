use super::*;
use crate::vcs::seed::{SeedCommit, commit_main};
use stale_reads::PausedReads;
use std::time::Duration;
use tokio::sync::Semaphore;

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
async fn updates_end_up_in_one_pack_so_clones_stop_comparing_them_again() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    bridge.native.seed_main().await;
    let versions = [5, 7, 9].map(|seed| slabs::large(300 * 1024, seed));
    for (version, clone) in versions.iter().zip(["first", "second", "third"]) {
        bridge
            .native
            .push_files("private", &owner, &[("/asset", version)])
            .await;
        bridge.clone_ok("private", Some(&owner), clone).await;
        wait_until(|| readable_packs(bridge.state()) == 1).await;
    }

    let kept = without_storage(bridge.state()).await;
    kept.clone_ok("private", Some(&owner), "kept").await;
    kept.ok("kept", None, &["fsck", "--full", "--strict"]).await;
    let head = ["rev-parse", "HEAD"];
    let cloned = kept.ok("kept", None, &head).await;
    assert_eq!(cloned, bridge.ok("third", None, &head).await);
    for (back, version) in versions.iter().rev().enumerate() {
        let size = format!("HEAD~{back}:asset");
        let size = kept.ok("kept", None, &["cat-file", "-s", &size]).await;
        assert_eq!(size, version.len().to_string());
    }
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

fn restarted(state: &AppState) -> AppState {
    let mut state = state.clone();
    state.blob_packs = Arc::new(crate::vcs::BlobPacks::new(u64::MAX));
    state.slab_reads = Arc::new(crate::vcs::SlabReads::new(false));
    state.main_trees = Arc::default();
    state
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_prepares_recent_repositories_once_and_leaves_only_encrypted_files() {
    let limit = Duration::from_secs(30);
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    bridge.native.seed_main().await;
    let asset = slabs::large(300 * 1024, 5);
    bridge
        .native
        .push_files("private", &owner, &[("/asset", &asset)])
        .await;
    bridge.clone_ok("private", Some(&owner), "before").await;
    let old = bridge.state();
    wait_until(|| readable_packs(old) == 1).await;
    assert!(old.blob_packs.expire(Duration::ZERO, Duration::MAX).await);

    let damaged = vec![0xff; 4096].into();
    let marker = "vcs/last-prepared-deployment";
    old.object_backend.put(marker, damaged).await.unwrap();
    let released = restarted(old);
    assert_eq!(released.prepare_for_release("first", limit).await, 1);
    assert_eq!(readable_packs(&released), 0);
    let idle = without_storage(&released).await;
    idle.clone_ok("private", Some(&owner), "prepared").await;
    idle.ok("prepared", None, &["fsck", "--full", "--strict"])
        .await;

    let released = restarted(old);
    assert_eq!(released.prepare_for_release("pushed", limit).await, 1);
    let direct = ViewRepo::serve(Native::of(released)).await;
    let direct = direct.without_repositories().await;
    let first = [("first", "after the release\n")];
    idle.commit("prepared", &first, "First").await;
    let to_main = "HEAD:refs/heads/main";
    let push = ["push", "--quiet", &direct.url("private"), to_main];
    idle.ok("prepared", Some(&owner), &push).await;

    let released = restarted(old);
    assert_eq!(released.prepare_for_release("second", limit).await, 1);
    bridge
        .native
        .push_files(
            "private",
            &owner,
            &[("/late", b"pushed to the old server\n")],
        )
        .await;
    let served = ViewRepo::serve(Native::of(released)).await;
    served.clone_ok("private", Some(&owner), "moved").await;
    assert_eq!(
        served.read("moved", "late").as_deref(),
        Some("pushed to the old server\n")
    );

    let crashed = restarted(old);
    assert_eq!(crashed.prepare_for_release("second", limit).await, 0);
    let too_slow = restarted(old);
    let none = Duration::ZERO;
    assert_eq!(too_slow.prepare_for_release("third", none).await, 0);
    bridge
        .native
        .sql("UPDATE scope_vcs_zone_frontiers SET updated_at_unix = updated_at_unix - 90000")
        .await;
    let quiet = restarted(old);
    assert_eq!(quiet.prepare_for_release("fourth", limit).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_prepares_only_what_fits_and_needs_no_turn_to_send_long_histories() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    for version in 0..8 {
        let model = slabs::large(700 * 1024, version);
        let files = [("/model", &model[..])];
        bridge.native.push_files("private", &owner, &files).await;
        bridge.remote_main("private", &owner).await;
    }
    let mut released = restarted(bridge.state());
    released.data_dir = Arc::new(released.data_dir.join("released"));
    let slots = &released.runtime_budgets;
    let turn = slots.admit_long_history(TEST_REPO_ID).await.ok();
    assert!(turn.is_some());
    let written = || {
        let files = files_on_disk(&released);
        let sizes = files.iter().map(|path| path.metadata().unwrap().len());
        sizes.sum::<u64>()
    };
    let limit = Duration::from_secs(30);
    assert_eq!(released.prepare_for_release("large", limit).await, 1);
    let prepared = written();
    assert!((1..=4 * 1024 * 1024).contains(&prepared), "{prepared}");
    let idle = without_storage(&released).await;
    idle.clone_ok("private", Some(&owner), "prepared").await;
    let count = ["rev-list", "--count", "HEAD"];
    assert_eq!(idle.ok("prepared", None, &count).await, "5");
}

#[tokio::test]
async fn a_release_prepares_the_next_repository_while_one_waits_for_storage() {
    let bridge = ViewRepo::serve(native().await).await;
    let (owner, state) = (owner(), bridge.state());
    let large = "stored outside the database\n".repeat(20_000);
    let files = [("/large", large.as_str())];
    bridge
        .native
        .push_files("private", &owner, &[("/large", large.as_bytes())])
        .await;
    bridge.remote_main("private", &owner).await;
    let name = serde_json::json!({ "name": "other" });
    state.post("/v1/repos", &owner, name).ok().await;
    let other = find_repo(state, TEST_REPO_OWNER, "other").await.unwrap();
    let commit = SeedCommit {
        id: "other-initial",
        message: "Other",
        occurred_at_unix: unix_now().cast_signed(),
    };
    commit_main(state, &other, commit, &files).await.unwrap();
    let url = bridge
        .url("private")
        .replace(TEST_REPO_ID, &other.record.id);
    bridge.ok("", Some(&owner), &["ls-remote", &url]).await;

    let mut released = restarted(state);
    let paused = Arc::new(PausedReads {
        stored: released.object_backend.clone(),
        reached: Semaphore::new(0),
        released: Semaphore::new(0),
    });
    released.object_backend = paused.clone();
    let both_reading = async {
        paused.reached.acquire().await.unwrap().forget();
        paused.released.add_permits(1);
        paused.released.acquire().await.unwrap().forget();
        paused.reached.acquire_many(2).await.unwrap().forget();
        paused.released.add_permits(1);
    };
    let preparing = released.prepare_for_release("first", Duration::from_secs(30));
    let together = async { tokio::join!(preparing, both_reading).0 };
    let prepared = tokio::time::timeout(Duration::from_secs(10), together).await;
    assert_eq!(prepared.unwrap(), 2);
}
