use super::*;
use crate::test_support::{TempDir, commit_all};
use scope_dependency_analyzer::{SnapshotManifest, SnapshotManifestEntry};
use scope_domain::dependency_analysis::{
    DEPENDENCY_ANALYZER_VERSION, DependencyEdge, DependencyEdgeKind, DependencyGap,
};
use std::{
    fs,
    sync::atomic::{AtomicUsize, Ordering},
};

fn repository() -> (TempDir, String) {
    let repo = TempDir::git_repo("dependency-snapshot", "main");
    fs::create_dir_all(repo.path().join("src")).unwrap();
    fs::create_dir_all(repo.path().join("internal")).unwrap();
    fs::write(
        repo.path().join("src/index.ts"),
        "import '../internal/client';\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("internal/client.ts"),
        "export const secret = 1;\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("tsconfig.json"),
        "{\"compilerOptions\":{\"baseUrl\":\".\"}}",
    )
    .unwrap();
    fs::write(
        repo.path().join("asset.png"),
        b"large asset contents are not analyzer inputs",
    )
    .unwrap();
    let commit = commit_all(repo.path(), "snapshot");
    (repo, commit)
}

fn output() -> AnalyzerOutput {
    AnalyzerOutput {
        analyzer_version: DEPENDENCY_ANALYZER_VERSION.into(),
        analyzed_files: vec!["src/index.ts".into(), "internal/client.ts".into()],
        unsupported_files: vec![],
        edges: vec![DependencyEdge {
            source_path: "src/index.ts".into(),
            target_path: "internal/client.ts".into(),
            kind: DependencyEdgeKind::Import,
        }],
        gaps: vec![DependencyGap {
            path: "src/index.ts".into(),
            reason: "dynamic import could not be resolved".into(),
        }],
        discovered_roots: Vec::new(),
    }
}

#[test]
fn snapshot_reads_committed_bytes_and_resolver_config_without_worktree_edits() {
    let (repo, commit) = repository();
    fs::write(repo.path().join("src/index.ts"), "uncommitted change").unwrap();
    fs::write(repo.path().join("new.ts"), "untracked file").unwrap();
    let token = CancellationToken::new();
    let directory = snapshot::materialize(repo.path(), &commit, &token).unwrap();
    let path = directory.path().to_path_buf();
    let manifest_path = directory.manifest_path().to_path_buf();
    assert_eq!(
        fs::read_to_string(path.join("src/index.ts")).unwrap(),
        "import '../internal/client';\n"
    );
    assert!(
        fs::read_to_string(path.join("tsconfig.json"))
            .unwrap()
            .contains("baseUrl")
    );
    assert!(!path.join("asset.png").exists());
    let manifest: SnapshotManifest =
        serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    assert!(manifest.files.contains(&SnapshotManifestEntry {
        path: "asset.png".into(),
        size_bytes: b"large asset contents are not analyzer inputs".len() as u64,
        materialized: false,
    }));
    assert!(!path.join("new.ts").exists());
    drop(directory);
    assert!(!path.exists());
    assert!(!manifest_path.exists());
}

#[test]
fn analysis_retains_edges_and_gaps_when_reusing_the_commit_cache() {
    let (repo, commit) = repository();
    let calls = AtomicUsize::new(0);
    let token = CancellationToken::new();
    let first = analyze_cached(repo.path(), &commit, &token, |_, _, _| {
        calls.fetch_add(1, Ordering::SeqCst);
        Ok(output())
    })
    .unwrap();
    let second = analyze_cached(repo.path(), &commit, &token, |_, _, _| {
        calls.fetch_add(1, Ordering::SeqCst);
        Ok(output())
    })
    .unwrap();
    assert_eq!(first.edges, output().edges);
    assert_eq!(first.gaps, output().gaps);
    assert_eq!(first, second);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn new_commit_and_wrong_cached_analyzer_version_require_new_analysis() {
    let (repo, commit) = repository();
    let token = CancellationToken::new();
    let first = analyze_cached(repo.path(), &commit, &token, |_, _, _| Ok(output())).unwrap();
    let cache_path = cache::path(repo.path(), &commit, &token).unwrap();
    let mut stale = first;
    stale.analyzer_version = "old-analyzer".into();
    cache::write(&cache_path, &stale).unwrap();
    let calls = AtomicUsize::new(0);
    analyze_cached(repo.path(), &commit, &token, |_, _, _| {
        calls.fetch_add(1, Ordering::SeqCst);
        Ok(output())
    })
    .unwrap();
    fs::write(
        repo.path().join("src/index.ts"),
        "export const publicValue = 1;",
    )
    .unwrap();
    let next = commit_all(repo.path(), "change imports");
    assert_ne!(commit, next);
    let result = analyze_cached(repo.path(), &next, &token, |source, _, _| {
        calls.fetch_add(1, Ordering::SeqCst);
        assert!(
            fs::read_to_string(source.join("src/index.ts"))
                .unwrap()
                .contains("publicValue")
        );
        let mut output = output();
        output.edges.clear();
        Ok(output)
    })
    .unwrap();
    assert_eq!(result.commit_oid, next);
    assert!(result.edges.is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn worktrees_share_analysis_for_the_same_commit() {
    let (repo, commit) = repository();
    let container = TempDir::new("dependency-worktree");
    let worktree = container.path().join("checkout");
    repo.run_git([
        "worktree",
        "add",
        "--detach",
        worktree.to_str().unwrap(),
        &commit,
    ]);
    let token = CancellationToken::new();
    assert_eq!(
        cache::path(repo.path(), &commit, &token).unwrap(),
        cache::path(&worktree, &commit, &token).unwrap()
    );
    analyze_cached(repo.path(), &commit, &token, |_, _, _| Ok(output())).unwrap();
    analyze_cached(&worktree, &commit, &token, |_, _, _| {
        panic!("worktree should reuse analysis")
    })
    .unwrap();
}

#[test]
fn mismatched_commit_or_invalid_cached_paths_are_not_reused() {
    let (repo, commit) = repository();
    let token = CancellationToken::new();
    let path = cache::path(repo.path(), &commit, &token).unwrap();
    let mut cached = StoredDependencyAnalysis::from_output(&commit, output()).unwrap();
    cached.commit_oid = "b".repeat(40);
    cache::write(&path, &cached).unwrap();
    assert!(cache::read(&path, &commit).is_none());
    cached.commit_oid = commit.clone();
    cached.edges[0].target_path = "../outside.ts".into();
    cache::write(&path, &cached).unwrap();
    assert!(cache::read(&path, &commit).is_none());
    fs::write(&path, "not JSON").unwrap();
    assert!(cache::read(&path, &commit).is_none());
}

#[test]
fn canceled_analysis_does_not_launch_or_publish_cache() {
    let (repo, commit) = repository();
    let token = CancellationToken::new();
    let path = cache::path(repo.path(), &commit, &token).unwrap();
    token.cancel();
    assert!(
        analyze_cached(repo.path(), &commit, &token, |_, _, _| panic!(
            "canceled analysis ran"
        ))
        .is_err()
    );
    assert!(!path.exists());
}
