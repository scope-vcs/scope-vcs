use super::*;
use crate::db::{MetadataStore, TestDatabaseTarget};
use crate::job_trace::test_support::queued_by;
use scope_domain::{
    account::UserAccount,
    dependency_analysis::{
        AnalyzerOutput, DependencyCheckStatus, DependencyCrossingSeverity, DependencyEdge,
        DependencyEdgeKind, DependencyFinding, StoredDependencyAnalysis,
    },
    dependency_graph::{
        DependencyGraph, DependencyGraphNodeInput, DependencyNodeCoverage, DependencyNodeKind,
        MAX_DEPENDENCY_FINDINGS,
    },
    repo_config::RepoConfigFileRule,
    repository::{RepoLifecycleState, Repository, git::GitHead},
    views::{ViewId, ZoneId},
};

mod polyglot;
mod projections;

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
    let owner = UserAccount {
        id: "dependency-owner-id".into(),
        handle: "dependency-owner".into(),
        email: "dependency-owner@scope.test".into(),
        email_verified: true,
    };
    let mut repository = Repository::new(
        &owner,
        "repo",
        ZoneId::parse("public").unwrap(),
        "repoi_dependency_test",
    )
    .unwrap();
    repository.record.lifecycle_state = RepoLifecycleState::Ready;
    repository.git_head = Some(GitHead::new("a".repeat(40), 1, 1));
    repository.repo_config.files.rules.push(RepoConfigFileRule {
        path: "/private.ts".into(),
        zone: ZoneId::parse("private").unwrap(),
    });
    repository
}

async fn seeded_store() -> MetadataStore {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    store
        .repositories()
        .replace_repository_for_tests(repository())
        .await
        .unwrap();
    store
}

async fn claim_job(
    store: &MetadataStore,
    worker: &str,
    now: u64,
    lease_seconds: u64,
) -> Option<DependencyAnalysisClaim> {
    store
        .jobs()
        .claim_dependency_analysis(worker, DEPENDENCY_ANALYZER_VERSION, now, lease_seconds)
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
                expected_graph(&initial.git_head.head_oid),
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
async fn changes_outside_content_keep_the_graph_current() {
    let store = seeded_store().await;
    let initial = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    store
        .jobs()
        .complete_dependency_analysis_claim(
            &initial,
            expected_graph(&initial.git_head.head_oid),
            NOW + 1,
        )
        .await
        .unwrap();
    store
        .repositories()
        .mutate_repository_for_tests(REPO_ID, Repository::bump_change_version)
        .await
        .unwrap();
    assert_eq!(
        read_state(&store).await.0.status,
        DependencyCheckStatus::Ready
    );
    assert!(claim_job(&store, "worker-b", NOW + 2, 30).await.is_none());
}

#[tokio::test]
async fn failed_refresh_retains_the_previous_graph() {
    let store = seeded_store().await;
    let initial = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    store
        .jobs()
        .complete_dependency_analysis_claim(
            &initial,
            expected_graph(&initial.git_head.head_oid),
            NOW + 1,
        )
        .await
        .unwrap();
    store
        .repositories()
        .mutate_repository_for_tests(REPO_ID, Repository::bump_content_version)
        .await
        .unwrap();
    let (updating, updating_graph) = read_state(&store).await;
    assert_eq!(updating.status, DependencyCheckStatus::Updating);
    assert_eq!(
        updating_graph.as_ref().unwrap().commit_oid,
        initial.git_head.head_oid
    );
    let refresh = claim_job(&store, "worker-b", NOW + 2, 30).await.unwrap();
    assert!(
        store
            .jobs()
            .fail_dependency_analysis_claim(
                &refresh,
                "reader failed",
                DependencyFailureKind::Retryable,
                NOW + 3
            )
            .await
            .unwrap()
    );

    let (failed, failed_graph) = read_state(&store).await;
    assert_eq!(failed.status, DependencyCheckStatus::Failed);
    assert_eq!(failed.error.as_deref(), Some("reader failed"));
    assert_eq!(failed_graph, updating_graph);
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
                expected_graph(&expired.git_head.head_oid),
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
async fn terminal_failure_is_not_retried_until_the_target_changes() {
    let store = seeded_store().await;
    let claim = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    assert!(
        store
            .jobs()
            .fail_dependency_analysis_claim(
                &claim,
                "too large",
                DependencyFailureKind::Terminal,
                NOW + 1
            )
            .await
            .unwrap()
    );
    let (failed, _) = read_state(&store).await;
    assert_eq!(failed.status, DependencyCheckStatus::Failed);
    assert_eq!(failed.error.as_deref(), Some("too large"));

    let after_longest_backoff = NOW + 2 + MAX_DEPENDENCY_RETRY_SECONDS as u64;
    assert_eq!(
        store
            .jobs()
            .enqueue_dependency_analysis_backfill(
                DEPENDENCY_ANALYZER_VERSION,
                after_longest_backoff,
                10
            )
            .await
            .unwrap(),
        0
    );
    assert!(
        claim_job(&store, "worker-b", after_longest_backoff, 30)
            .await
            .is_none()
    );

    store
        .repositories()
        .mutate_repository_for_tests(REPO_ID, |repository| {
            repository.bump_content_version();
            repository.git_head = Some(GitHead::new("c".repeat(40), 2, 2));
        })
        .await
        .unwrap();
    assert_eq!(
        read_state(&store).await.0.status,
        DependencyCheckStatus::Pending
    );
    let retried = claim_job(&store, "worker-b", after_longest_backoff, 30)
        .await
        .unwrap();
    assert_eq!(retried.git_head.head_oid, "c".repeat(40));
}

#[tokio::test]
async fn repository_recreation_fences_the_old_incarnation() {
    let store = seeded_store().await;
    let old = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    let mut recreated = repository();
    recreated.record.incarnation_id = "repoi_dependency_recreated".into();
    recreated.git_head = Some(GitHead::new("b".repeat(40), 1, 1));
    store
        .repositories()
        .recreate_repository_for_tests(recreated)
        .await
        .unwrap();
    store
        .jobs()
        .enqueue_dependency_analysis_backfill(DEPENDENCY_ANALYZER_VERSION, NOW + 1, 10)
        .await
        .unwrap();

    assert_eq!(
        store
            .jobs()
            .complete_dependency_analysis_claim(
                &old,
                expected_graph(&old.git_head.head_oid),
                NOW + 2
            )
            .await
            .unwrap(),
        DependencyCompletion::Stale
    );
    let current = claim_job(&store, "worker-b", NOW + 2, 30).await.unwrap();
    assert_eq!(
        current.incarnation.incarnation_id(),
        "repoi_dependency_recreated"
    );
    assert_eq!(current.git_head.head_oid, "b".repeat(40));
}

#[tokio::test]
async fn repeated_backfill_preserves_a_lease_and_repository_updates_enqueue_new_work() {
    let store = seeded_store().await;
    let claim = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    store
        .jobs()
        .enqueue_dependency_analysis_backfill(DEPENDENCY_ANALYZER_VERSION, NOW + 1, 10)
        .await
        .unwrap();
    assert!(
        store
            .jobs()
            .renew_dependency_analysis_claim(&claim, NOW + 2, 30)
            .await
            .unwrap()
    );
    store
        .jobs()
        .complete_dependency_analysis_claim(
            &claim,
            expected_graph(&claim.git_head.head_oid),
            NOW + 3,
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .jobs()
            .enqueue_dependency_analysis_backfill(DEPENDENCY_ANALYZER_VERSION, NOW + 4, 10)
            .await
            .unwrap(),
        0
    );

    store
        .repositories()
        .mutate_repository_for_tests(REPO_ID, |repository| {
            repository.bump_content_version();
            repository.git_head = Some(GitHead::new("c".repeat(40), 2, 2));
        })
        .await
        .unwrap();
    let content_update = claim_job(&store, "worker-b", NOW + 5, 30).await.unwrap();
    assert_eq!(content_update.content_version, 2);
    assert_eq!(content_update.git_head.head_oid, "c".repeat(40));
    assert!(!content_update.reusable_graph);
}

#[tokio::test]
async fn failed_first_page_job_does_not_starve_later_backfill_candidates() {
    let store = seeded_store().await;
    let first = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    assert!(
        store
            .jobs()
            .fail_dependency_analysis_claim(
                &first,
                "reader failed",
                DependencyFailureKind::Retryable,
                NOW + 1
            )
            .await
            .unwrap()
    );

    let mut second = repository();
    second.record.id = "dependency-owner/second".into();
    second.record.name = "second".into();
    second.record.incarnation_id = "repoi_dependency_second".into();
    second.graph.repo_id = second.record.id.clone();
    store
        .repositories()
        .replace_repository_for_tests(second)
        .await
        .unwrap();
    assert_eq!(
        store
            .jobs()
            .enqueue_dependency_analysis_backfill(DEPENDENCY_ANALYZER_VERSION, NOW + 2, 1,)
            .await
            .unwrap(),
        1
    );
    let second = claim_job(&store, "worker-b", NOW + 2, 30).await.unwrap();
    assert_eq!(
        second.incarnation.repository_id(),
        "dependency-owner/second"
    );
}

#[tokio::test]
async fn a_claim_carries_the_trace_that_queued_it() {
    let store = seeded_store().await;
    queued_by(
        "trace-dependency-push",
        store
            .jobs()
            .enqueue_dependency_analysis_backfill(DEPENDENCY_ANALYZER_VERSION, NOW, 10),
    )
    .await
    .unwrap();

    let claim = claim_job(&store, "worker-a", NOW, 30).await.unwrap();

    assert_eq!(
        claim.queued_trace,
        QueuedTrace::from_column(Some("trace-dependency-push".into()))
    );
}

#[tokio::test]
async fn older_analyzer_version_graph_is_marked_updating_and_backfilled() {
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

    let store = seeded_store().await;
    let first = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    store
        .jobs()
        .complete_dependency_analysis_claim(
            &first,
            expected_graph(&first.git_head.head_oid),
            NOW + 1,
        )
        .await
        .unwrap();
    store
        .db
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE scope_dependency_graphs SET analyzer_version = $1 WHERE repo_id = $2",
            [
                "oxc_parser@0.155.0+oxc_resolver@11.24.3+scope-5".into(),
                REPO_ID.into(),
            ],
        ))
        .await
        .unwrap();

    let (state, graph) = read_state(&store).await;
    assert_eq!(state.status, DependencyCheckStatus::Updating);
    assert!(graph.is_some());
    assert!(state.error.is_none());
    assert_eq!(
        store
            .jobs()
            .enqueue_dependency_analysis_backfill(DEPENDENCY_ANALYZER_VERSION, NOW + 2, 10)
            .await
            .unwrap(),
        1
    );
    let upgrade = claim_job(&store, "worker-b", NOW + 2, 30).await.unwrap();
    assert!(!upgrade.reusable_graph);
}

#[tokio::test]
async fn unsupported_only_graph_reports_unsupported_status() {
    let store = seeded_store().await;
    let claim = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    let unsupported = DependencyGraph::from_parts(
        claim.git_head.head_oid.as_str(),
        scope_domain::dependency_analysis::ExtractorVersions::js_ts_default(),
        vec![DependencyGraphNodeInput {
            kind: DependencyNodeKind::File,
            key: "README.md".into(),
            language: None,
            coverage: DependencyNodeCoverage::Unsupported,
        }],
        Vec::new(),
        Vec::new(),
    );
    store
        .jobs()
        .complete_dependency_analysis_claim(&claim, unsupported, NOW + 1)
        .await
        .unwrap();
    let (state, _) = read_state(&store).await;
    assert_eq!(state.status, DependencyCheckStatus::Unsupported);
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

async fn graph_heads(store: &MetadataStore) -> Vec<String> {
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

    store
        .db
        .query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT head_oid FROM scope_dependency_graphs WHERE repo_id = $1 ORDER BY head_oid",
            [REPO_ID.into()],
        ))
        .await
        .unwrap()
        .iter()
        .map(|row| row.try_get::<String>("", "head_oid").unwrap())
        .collect()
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
        .complete_dependency_analysis_claim(
            &claim,
            expected_graph(&claim.git_head.head_oid),
            NOW + 1,
        )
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
async fn a_new_commit_replaces_the_previous_graph_for_the_view() {
    let store = seeded_store().await;
    let first = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    store
        .jobs()
        .complete_dependency_analysis_claim(
            &first,
            expected_graph(&first.git_head.head_oid),
            NOW + 1,
        )
        .await
        .unwrap();
    let old_key = graph_state(&store, "dependency-owner-id")
        .await
        .unwrap()
        .graph_key
        .unwrap();
    store
        .repositories()
        .mutate_repository_for_tests(REPO_ID, |repository| {
            repository.bump_content_version();
            repository.git_head = Some(GitHead::new("c".repeat(40), 2, 2));
        })
        .await
        .unwrap();
    let updating = graph_state(&store, "dependency-owner-id").await.unwrap();
    assert_eq!(updating.status, DependencyCheckStatus::Updating);
    assert_eq!(updating.graph_key, Some(old_key.clone()));

    let second = claim_job(&store, "worker-b", NOW + 2, 30).await.unwrap();
    store
        .jobs()
        .complete_dependency_analysis_claim(
            &second,
            expected_graph(&second.git_head.head_oid),
            NOW + 3,
        )
        .await
        .unwrap();

    assert_eq!(graph_heads(&store).await, vec!["c".repeat(40)]);
    let ready = graph_state(&store, "dependency-owner-id").await.unwrap();
    assert_eq!(ready.status, DependencyCheckStatus::Ready);
    let new_key = ready.graph_key.unwrap();
    assert_ne!(new_key.view_manifest_hash, old_key.view_manifest_hash);
    assert!(
        store
            .repositories()
            .load_dependency_graph(&old_key)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .repositories()
            .load_dependency_graph(&new_key)
            .await
            .unwrap(),
        Some(expected_graph(&"c".repeat(40)))
    );
}

#[tokio::test]
async fn backfill_rebuilds_a_deleted_graph_without_marking_it_reusable() {
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

    let store = seeded_store().await;
    let first = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    store
        .jobs()
        .complete_dependency_analysis_claim(
            &first,
            expected_graph(&first.git_head.head_oid),
            NOW + 1,
        )
        .await
        .unwrap();
    store
        .db
        .execute_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "DELETE FROM scope_dependency_graphs",
        ))
        .await
        .unwrap();
    assert_eq!(
        graph_state(&store, "dependency-owner-id")
            .await
            .unwrap()
            .status,
        DependencyCheckStatus::Pending
    );
    let jobs = store.jobs();
    let backfill =
        || jobs.enqueue_dependency_analysis_backfill(DEPENDENCY_ANALYZER_VERSION, NOW + 2, 10);
    assert_eq!(backfill().await.unwrap(), 1);

    let rebuilt = claim_job(&store, "worker-b", NOW + 2, 30).await.unwrap();
    assert!(!rebuilt.reusable_graph);
    store
        .jobs()
        .complete_dependency_analysis_claim(
            &rebuilt,
            expected_graph(&rebuilt.git_head.head_oid),
            NOW + 3,
        )
        .await
        .unwrap();

    let state = graph_state(&store, "dependency-owner-id").await.unwrap();
    assert_eq!(state.status, DependencyCheckStatus::Ready);
    assert_eq!(graph_heads(&store).await, vec!["a".repeat(40)]);
    assert_eq!(backfill().await.unwrap(), 0);
}

#[tokio::test]
async fn backfill_skips_healthy_repositories_before_later_candidates() {
    let store = seeded_store().await;
    let first = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    store
        .jobs()
        .complete_dependency_analysis_claim(
            &first,
            expected_graph(&first.git_head.head_oid),
            NOW + 1,
        )
        .await
        .unwrap();

    let owner = UserAccount {
        id: "dependency-owner-id".into(),
        handle: "dependency-owner".into(),
        email: "dependency-owner@scope.test".into(),
        email_verified: true,
    };
    let mut pending_repo = Repository::new(
        &owner,
        "repo-pending",
        ZoneId::parse("public").unwrap(),
        "repoi_dependency_pending",
    )
    .unwrap();
    pending_repo.record.lifecycle_state = RepoLifecycleState::Ready;
    pending_repo.git_head = Some(GitHead::new("b".repeat(40), 1, 1));
    store
        .repositories()
        .replace_repository_for_tests(pending_repo)
        .await
        .unwrap();

    let enqueued = store
        .jobs()
        .enqueue_dependency_analysis_backfill(DEPENDENCY_ANALYZER_VERSION, NOW + 2, 1)
        .await
        .unwrap();
    assert_eq!(enqueued, 1);
}
