use super::*;
use crate::db::sql::PgConnExt;
use crate::db::test_support::{ready_repository, test_user};
use crate::db::{MetadataStore, TestDatabaseTarget};
use scope_domain::dependency_analysis::DEPENDENCY_ANALYZER_VERSION;
use scope_domain::{
    dependency_analysis::{
        AnalyzerOutput, DependencyCheckStatus, DependencyCrossingSeverity, DependencyEdge,
        DependencyEdgeKind, DependencyFinding, StoredDependencyAnalysis,
    },
    dependency_graph::{DependencyGraph, MAX_DEPENDENCY_FINDINGS},
    repo_config::RepoConfigFileRule,
    repository::Repository,
    views::{ViewId, ZoneId},
};

const NOW: u64 = 1_700_000_000;
const REPO_ID: &str = "dependency-owner/repo";

fn output() -> AnalyzerOutput {
    AnalyzerOutput {
        analyzer_version: DEPENDENCY_ANALYZER_VERSION.into(),
        analyzed_files: vec!["public.ts".into(), "private.ts".into()],
        unsupported_files: Vec::new(),
        edges: vec![DependencyEdge {
            source_path: "public.ts".into(),
            target_path: "private.ts".into(),
            kind: DependencyEdgeKind::Import,
        }],
        gaps: Vec::new(),
        discovered_roots: Vec::new(),
    }
}

fn repository() -> Repository {
    let owner = test_user("dependency-owner-id", "dependency-owner");
    let mut repository = ready_repository(&owner, "repo", "repoi_dependency_test");
    repository.repo_config.files.rules.push(RepoConfigFileRule {
        path: "/private.ts".into(),
        zone: ZoneId::parse("private").unwrap(),
    });
    repository
}

async fn seeded_store() -> MetadataStore {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    seed_repository(&store, repository(), 'a').await;
    store
}

async fn seed_repository(store: &MetadataStore, repository: Repository, main: char) {
    let repo_id = repository.record.id.clone();
    store
        .repositories()
        .replace_repository_for_tests(repository)
        .await
        .unwrap();
    advance_main(store, &repo_id, main, 1).await;
}

async fn advance_main(store: &MetadataStore, repo_id: &str, main: char, repo_seq: i64) {
    store
        .db
        .pg_exec(
            "INSERT INTO scope_vcs_main_states (repo_id, main_oid, repo_seq) VALUES ($1, $2, $3)",
            [
                repo_id.into(),
                main.to_string().repeat(40).into(),
                repo_seq.into(),
            ],
        )
        .await
        .unwrap();
}

async fn claim_job(
    store: &MetadataStore,
    worker: &str,
    now: u64,
    lease_seconds: u64,
) -> Option<DependencyAnalysisClaim> {
    store
        .jobs()
        .claim_dependency_analysis(worker, DEPENDENCY_ANALYZER_VERSION, now, lease_seconds, &[])
        .await
        .unwrap()
}

async fn read_state(
    store: &MetadataStore,
) -> (MaintainerDependencyGraphState, Option<DependencyGraph>) {
    let state = graph_state(store, "dependency-owner-id").await.unwrap();
    let graph = match &state.graph_key {
        Some(key) => store
            .repositories()
            .load_dependency_graph(key)
            .await
            .unwrap(),
        None => None,
    };
    (state, graph)
}

async fn schedule_and_claim(
    store: &MetadataStore,
    worker: &str,
    now: u64,
    lease_seconds: u64,
) -> DependencyAnalysisClaim {
    store
        .jobs()
        .enqueue_dependency_analysis_backfill(DEPENDENCY_ANALYZER_VERSION, now, 10)
        .await
        .unwrap();
    claim_job(store, worker, now, lease_seconds).await.unwrap()
}

#[tokio::test]
async fn retained_edges_are_reevaluated_and_stale_policy_completion_is_rejected() {
    let store = seeded_store().await;
    let initial = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    assert!(!initial.reusable_graph);
    assert_eq!(
        store
            .jobs()
            .complete_dependency_analysis_claim(
                &initial,
                expected_graph(&initial.head_oid),
                NOW + 1
            )
            .await
            .unwrap(),
        DependencyCompletion::Completed
    );
    let (current, graph) = read_state(&store).await;
    assert_eq!(current.status, DependencyCheckStatus::Ready);
    assert_eq!(
        graph
            .unwrap()
            .crossings(&current.repo_config, MAX_DEPENDENCY_FINDINGS)
            .unwrap()
            .findings,
        vec![DependencyFinding {
            source_path: "public.ts".into(),
            target_path: "private.ts".into(),
            source_label: ZoneId::parse("public").unwrap(),
            target_label: ZoneId::parse("private").unwrap(),
            exposed_views: vec![ViewId::parse("public").unwrap()],
            severity: DependencyCrossingSeverity::Anyone,
        }]
    );

    store
        .repositories()
        .mutate_repository_for_tests(REPO_ID, |repository| {
            repository.repo_config.files.rules.clear();
            repository.bump_content_version();
        })
        .await
        .unwrap();
    let old_policy = claim_job(&store, "worker-a", NOW + 2, 30).await.unwrap();
    assert!(old_policy.reusable_graph);

    store
        .repositories()
        .mutate_repository_for_tests(REPO_ID, Repository::bump_content_version)
        .await
        .unwrap();
    assert_eq!(
        store
            .jobs()
            .complete_reused_dependency_analysis_claim(&old_policy, NOW + 3)
            .await
            .unwrap(),
        DependencyCompletion::Stale
    );
    let (updating, graph) = read_state(&store).await;
    assert_eq!(updating.status, DependencyCheckStatus::Updating);
    assert!(graph.is_some());

    let current_policy = claim_job(&store, "worker-b", NOW + 3, 30).await.unwrap();
    assert!(current_policy.reusable_graph);
    assert_eq!(
        store
            .jobs()
            .complete_reused_dependency_analysis_claim(&current_policy, NOW + 4)
            .await
            .unwrap(),
        DependencyCompletion::Completed
    );
    let (refreshed, graph) = read_state(&store).await;
    assert_eq!(refreshed.status, DependencyCheckStatus::Ready);
    assert!(
        graph
            .unwrap()
            .crossings(&refreshed.repo_config, MAX_DEPENDENCY_FINDINGS)
            .unwrap()
            .findings
            .is_empty()
    );
}

#[tokio::test]
async fn expired_completion_is_rejected_and_failure_uses_backoff() {
    let store = seeded_store().await;
    let expired = schedule_and_claim(&store, "worker-a", NOW, 5).await;
    assert_eq!(
        store
            .jobs()
            .complete_dependency_analysis_claim(
                &expired,
                expected_graph(&expired.head_oid),
                NOW + 5
            )
            .await
            .unwrap(),
        DependencyCompletion::Stale
    );

    let reclaimed = claim_job(&store, "worker-b", NOW + 5, 30).await.unwrap();
    assert!(
        store
            .jobs()
            .fail_dependency_analysis_claim(
                &reclaimed,
                "reader failed",
                DependencyFailureKind::Retryable,
                NOW + 6
            )
            .await
            .unwrap()
    );
    assert!(claim_job(&store, "worker-c", NOW + 10, 30).await.is_none());
    assert!(claim_job(&store, "worker-c", NOW + 11, 30).await.is_some());
}

#[tokio::test]
async fn repository_recreation_fences_the_old_incarnation() {
    let store = seeded_store().await;
    let old = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    let mut recreated = repository();
    recreated.record.incarnation_id = "repoi_dependency_recreated".into();
    store
        .repositories()
        .recreate_repository_for_tests(recreated)
        .await
        .unwrap();
    advance_main(&store, REPO_ID, 'b', 1).await;
    store
        .jobs()
        .enqueue_dependency_analysis_backfill(DEPENDENCY_ANALYZER_VERSION, NOW + 1, 10)
        .await
        .unwrap();

    assert_eq!(
        store
            .jobs()
            .complete_dependency_analysis_claim(&old, expected_graph(&old.head_oid), NOW + 2)
            .await
            .unwrap(),
        DependencyCompletion::Stale
    );
    let current = claim_job(&store, "worker-b", NOW + 2, 30).await.unwrap();
    assert_eq!(
        current.incarnation.incarnation_id(),
        "repoi_dependency_recreated"
    );
    assert_eq!(current.head_oid, "b".repeat(40));
}

async fn graph_state(
    store: &MetadataStore,
    user_id: &str,
) -> Option<MaintainerDependencyGraphState> {
    store
        .repositories()
        .maintainer_dependency_graph_state("dependency-owner", "repo", user_id)
        .await
        .unwrap()
}

fn expected_graph(head_oid: &str) -> scope_domain::dependency_graph::DependencyGraph {
    scope_domain::dependency_graph::DependencyGraph::from_analysis(
        &StoredDependencyAnalysis::from_output(head_oid, output()).unwrap(),
    )
}

#[tokio::test]
async fn completion_stores_a_graph_that_maintainers_can_load_by_key() {
    let store = seeded_store().await;
    assert_eq!(
        graph_state(&store, "dependency-owner-id")
            .await
            .unwrap()
            .status,
        DependencyCheckStatus::Pending
    );
    let claim = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    store
        .jobs()
        .complete_dependency_analysis_claim(&claim, expected_graph(&claim.head_oid), NOW + 1)
        .await
        .unwrap();

    let state = graph_state(&store, "dependency-owner-id").await.unwrap();
    assert_eq!(state.status, DependencyCheckStatus::Ready);
    assert!(state.error.is_none());
    assert_eq!(state.repo_config, repository().repo_config);
    let key = state.graph_key.unwrap();
    assert_eq!(
        key,
        DependencyGraphCacheKey {
            repo_id: REPO_ID.into(),
            incarnation_id: "repoi_dependency_test".into(),
            view_id: repository().repo_config.views().full().as_str().into(),
            view_manifest_hash: scope_domain::dependency_analysis::full_view_manifest_hash(
                repository().repo_config.views().full(),
                &"a".repeat(40),
            ),
            extractor_versions_key:
                scope_domain::dependency_analysis::ExtractorVersions::js_ts_default()
                    .canonical_key(),
            head_oid: "a".repeat(40),
        }
    );
    assert_eq!(
        store
            .repositories()
            .load_dependency_graph(&key)
            .await
            .unwrap(),
        Some(expected_graph(&"a".repeat(40)))
    );
    let mut other_incarnation = key.clone();
    other_incarnation.incarnation_id = "repoi_dependency_recreated".into();
    assert!(
        store
            .repositories()
            .load_dependency_graph(&other_incarnation)
            .await
            .unwrap()
            .is_none()
    );
    assert!(graph_state(&store, "stranger-id").await.is_none());
}

#[tokio::test]
async fn a_repository_projecting_views_does_not_take_the_next_worker() {
    let store = seeded_store().await;
    let mut other = repository();
    other.record.id = "dependency-owner/second".into();
    other.record.name = "second".into();
    other.record.incarnation_id = "repoi_second".into();
    seed_repository(&store, other, 'b').await;
    let jobs = store.jobs();
    jobs.enqueue_dependency_analysis_backfill(DEPENDENCY_ANALYZER_VERSION, NOW, 10)
        .await
        .unwrap();
    let next = jobs
        .claim_dependency_analysis(
            "worker-b",
            DEPENDENCY_ANALYZER_VERSION,
            NOW,
            30,
            &[REPO_ID.into()],
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next.incarnation.repository_id(), "dependency-owner/second");
    let deferred = claim_job(&store, "worker-a", NOW, 30).await.unwrap();
    assert_eq!(deferred.incarnation.repository_id(), REPO_ID);

    jobs.fail_dependency_analysis_claim(
        &deferred,
        "unsupported",
        DependencyFailureKind::Terminal,
        NOW + 1,
    )
    .await
    .unwrap();
    let due = NOW + 1 + backfill::VIEW_PROJECTION_RETRY_SECONDS;
    assert!(
        jobs.claim_terminal_view_projections(DEPENDENCY_ANALYZER_VERSION, due, &[REPO_ID.into()])
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        jobs.claim_terminal_view_projections(DEPENDENCY_ANALYZER_VERSION, due, &[])
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn one_claim_leaves_the_other_repositories_to_the_next_worker() {
    let store = seeded_store().await;
    let enqueue = async || {
        store
            .jobs()
            .enqueue_dependency_analysis_backfill(DEPENDENCY_ANALYZER_VERSION, NOW, 10)
            .await
            .unwrap()
    };
    assert_eq!(enqueue().await, 1);
    let statistics = "ANALYZE scope_dependency_analysis_jobs";
    store.db.pg_run(statistics, []).await.unwrap();
    for name in ["second", "third"] {
        let mut other = repository();
        other.record.id = format!("dependency-owner/{name}");
        other.record.name = name.into();
        other.record.incarnation_id = format!("repoi_{name}");
        seed_repository(&store, other, 'a').await;
    }
    assert_eq!(enqueue().await, 2);

    let mut claimed = Vec::new();
    while let Some(claim) = claim_job(&store, "worker", NOW, 60).await {
        claimed.push(claim.incarnation.repository_id().to_owned());
    }
    assert_eq!(
        claimed,
        [REPO_ID, "dependency-owner/second", "dependency-owner/third"]
    );
}
