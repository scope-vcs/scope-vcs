use super::*;
use crate::git::{
    cache::RepositoryGitCache,
    test_repo::{TestRepo, pinned_identity_git},
};
use scope_domain::repository::RepositoryIncarnation;

fn write_blob(repo: &Path, content: &str) -> String {
    pinned_identity_git(repo, &["hash-object", "-w", "--stdin"], Some(content))
}

fn idle_pids(readers: &GitBlobReaders) -> Vec<u32> {
    readers
        .lock()
        .idle
        .iter()
        .map(|idle| idle.reader.child.id())
        .collect()
}

fn assert_reaped(pid: u32) {
    let signalled = Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(!signalled.success(), "git cat-file {pid} was not reaped");
}

#[test]
fn one_process_serves_repeated_reads_and_skips_oversized_blobs() {
    let repo = TestRepo::init();
    let small = write_blob(&repo, "small");
    let large = write_blob(&repo, "larger than the limit");
    let readers = GitBlobReaders::new();

    assert_eq!(
        readers.read_blob(&repo, &small, 5).unwrap(),
        BlobRead::Content(b"small".to_vec())
    );
    let pids = idle_pids(&readers);
    assert_eq!(
        readers.read_blob(&repo, &large, 5).unwrap(),
        BlobRead::TooLarge { size_bytes: 21 }
    );
    assert_eq!(
        readers.read_blob(&repo, &small, 5).unwrap(),
        BlobRead::Content(b"small".to_vec())
    );
    assert_eq!(idle_pids(&readers), pids);
    assert_eq!(pids.len(), 1);
}

#[test]
fn stale_process_is_recycled_before_reporting_a_missing_object() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo.git");
    let original = TestRepo::init();
    std::fs::rename(original.path(), &path).unwrap();
    let first = write_blob(&path, "first");
    let readers = GitBlobReaders::new();
    readers.read_blob(&path, &first, 64).unwrap();
    let [stale] = idle_pids(&readers)[..] else {
        panic!("expected one pooled reader");
    };

    std::fs::rename(&path, root.path().join("evicted.git")).unwrap();
    let rebuilt = TestRepo::init();
    std::fs::rename(rebuilt.path(), &path).unwrap();
    let installed = write_blob(&path, "installed later");

    assert_eq!(
        readers.read_blob(&path, &installed, 64).unwrap(),
        BlobRead::Content(b"installed later".to_vec())
    );
    assert_reaped(stale);
    let missing = readers.read_blob(&path, &first, 64).unwrap_err();
    assert!(missing.operator_diagnostic().contains("is missing"));
}

#[test]
fn evicted_and_closed_readers_are_reaped() {
    let repo = TestRepo::init();
    let readers = GitBlobReaders::new();
    let canonical = repo.path().canonicalize().unwrap();
    let spawn = || BatchReader::spawn(&canonical).unwrap();
    let (evictions, _) = readers.checkout(&canonical);
    let oldest = spawn();
    let oldest_pid = oldest.child.id();
    readers.give_back(canonical.clone(), evictions, oldest);
    for _ in 0..MAX_IDLE_READERS {
        readers.give_back(canonical.clone(), evictions, spawn());
    }
    assert_reaped(oldest_pid);
    let pids = idle_pids(&readers);
    assert_eq!(pids.len(), MAX_IDLE_READERS);

    readers.close();

    assert!(idle_pids(&readers).is_empty());
    for pid in pids {
        assert_reaped(pid);
    }
}

#[test]
fn evicting_a_cached_repository_reaps_its_pooled_and_checked_out_readers() {
    let root = tempfile::tempdir().unwrap();
    let cache = RepositoryGitCache::new(root.path().join("cache"), 1 << 30).unwrap();
    let incarnation = RepositoryIncarnation::new("owner/repo", "repoi_evicted").unwrap();
    let path = cache.path_for(&incarnation);
    let original = TestRepo::init();
    std::fs::rename(original.path(), &path).unwrap();
    let blob = write_blob(&path, "cached");
    let readers = cache.blob_readers();
    let canonical = path.canonicalize().unwrap();
    let (evictions, None) = readers.checkout(&canonical) else {
        panic!("expected an empty pool");
    };
    let checked_out = BatchReader::spawn(&canonical).unwrap();
    let checked_out_pid = checked_out.child.id();
    readers.read_blob(&path, &blob, 64).unwrap();
    let [pooled] = idle_pids(readers)[..] else {
        panic!("expected one pooled reader");
    };

    assert!(cache.remove(&incarnation).unwrap());
    readers.give_back(canonical, evictions, checked_out);

    assert!(idle_pids(readers).is_empty());
    assert_reaped(pooled);
    assert_reaped(checked_out_pid);
}
