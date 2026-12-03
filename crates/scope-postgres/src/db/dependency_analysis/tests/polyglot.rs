use super::*;
use scope_domain::{
    dependency_analysis::{
        ExtractorVersions, JS_TS_EXTRACTOR, RUST_EXTRACTOR, RUST_EXTRACTOR_VERSION,
    },
    dependency_graph::{
        DependencyEdgePrecision, DependencyGraph, DependencyGraphEdgeInput,
        DependencyGraphNodeInput, DependencyNodeCoverage, DependencyNodeKind,
    },
};
use std::collections::BTreeMap;

fn polyglot_versions() -> ExtractorVersions {
    ExtractorVersions::from(BTreeMap::from([
        (
            JS_TS_EXTRACTOR.to_string(),
            DEPENDENCY_ANALYZER_VERSION.to_string(),
        ),
        (
            RUST_EXTRACTOR.to_string(),
            RUST_EXTRACTOR_VERSION.to_string(),
        ),
    ]))
}

fn polyglot_graph(head_oid: &str) -> DependencyGraph {
    DependencyGraph::from_parts(
        head_oid,
        polyglot_versions(),
        vec![DependencyGraphNodeInput {
            kind: DependencyNodeKind::Package,
            key: "cargo:solo".into(),
            language: Some("rust".into()),
            coverage: DependencyNodeCoverage::Package,
        }],
        vec![
            DependencyGraphEdgeInput {
                source_kind: DependencyNodeKind::File,
                source_key: "public.ts".into(),
                target_kind: DependencyNodeKind::File,
                target_key: "private.ts".into(),
                kind: DependencyEdgeKind::Import,
                precision: DependencyEdgePrecision::Confirmed,
            },
            DependencyGraphEdgeInput {
                source_kind: DependencyNodeKind::File,
                source_key: "src/lib.rs".into(),
                target_kind: DependencyNodeKind::File,
                target_key: "src/child.rs".into(),
                kind: DependencyEdgeKind::Module,
                precision: DependencyEdgePrecision::Confirmed,
            },
        ],
        Vec::new(),
    )
}

#[tokio::test]
async fn polyglot_graphs_are_found_kept_on_reuse_and_satisfy_backfill() {
    let store = seeded_store().await;
    let head = "a".repeat(40);
    let first = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    store
        .jobs()
        .complete_dependency_analysis_claim(&first, output(), Some(polyglot_graph(&head)), NOW + 1)
        .await
        .unwrap();

    let state = graph_state(&store, "dependency-owner-id").await.unwrap();
    assert_eq!(state.status, DependencyCheckStatus::Ready);
    let key = state.graph_key.unwrap();
    assert_eq!(
        key.extractor_versions_key,
        polyglot_versions().canonical_key()
    );
    assert_eq!(
        store
            .repositories()
            .load_dependency_graph(&key)
            .await
            .unwrap(),
        Some(polyglot_graph(&head))
    );
    let jobs = store.jobs();
    let backfill =
        |now| jobs.enqueue_dependency_analysis_backfill(DEPENDENCY_ANALYZER_VERSION, now, 10);
    assert_eq!(backfill(NOW + 2).await.unwrap(), 0);

    store
        .repositories()
        .mutate_repository_for_tests(REPO_ID, Repository::bump_content_version)
        .await
        .unwrap();
    let reused = claim_job(&store, "worker-b", NOW + 3, 30).await.unwrap();
    assert!(reused.reusable_analysis.is_some());
    store
        .jobs()
        .complete_reused_dependency_analysis_claim(&reused, NOW + 4)
        .await
        .unwrap();

    let state = graph_state(&store, "dependency-owner-id").await.unwrap();
    assert_eq!(state.status, DependencyCheckStatus::Ready);
    assert_eq!(state.graph_key, Some(key.clone()));
    assert_eq!(
        store
            .repositories()
            .load_dependency_graph(&key)
            .await
            .unwrap(),
        Some(polyglot_graph(&head))
    );
    assert_eq!(graph_heads(&store).await, vec![head]);
    assert_eq!(backfill(NOW + 5).await.unwrap(), 0);
}

#[tokio::test]
async fn a_polyglot_graph_for_another_commit_is_rejected() {
    let store = seeded_store().await;
    let claim = schedule_and_claim(&store, "worker-a", NOW, 30).await;

    let error = store
        .jobs()
        .complete_dependency_analysis_claim(
            &claim,
            output(),
            Some(polyglot_graph(&"b".repeat(40))),
            NOW + 1,
        )
        .await
        .unwrap_err();

    assert!(error.message.contains("commit does not match"));
    assert!(graph_heads(&store).await.is_empty());
}

#[tokio::test]
async fn a_rust_only_repository_is_ready_when_its_polyglot_graph_analyzed_the_sources() {
    let store = seeded_store().await;
    let head = "a".repeat(40);
    let claim = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    let js_ts_output = AnalyzerOutput {
        analyzer_version: DEPENDENCY_ANALYZER_VERSION.into(),
        analyzed_files: Vec::new(),
        unsupported_files: vec!["src/lib.rs".into()],
        edges: Vec::new(),
        gaps: Vec::new(),
        discovered_roots: Vec::new(),
    };
    let graph = DependencyGraph::from_parts(
        head.as_str(),
        polyglot_versions(),
        vec![DependencyGraphNodeInput {
            kind: DependencyNodeKind::File,
            key: "src/lib.rs".into(),
            language: Some("rust".into()),
            coverage: DependencyNodeCoverage::Analyzed,
        }],
        Vec::new(),
        Vec::new(),
    );

    store
        .jobs()
        .complete_dependency_analysis_claim(&claim, js_ts_output, Some(graph), NOW + 1)
        .await
        .unwrap();

    assert_eq!(
        graph_state(&store, "dependency-owner-id")
            .await
            .unwrap()
            .status,
        DependencyCheckStatus::Ready
    );
    let report = read_report(&store).await.report.unwrap();
    assert!(report.unsupported_files.is_empty());
    assert!(!report.is_unsupported());
}
