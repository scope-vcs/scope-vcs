use super::*;
use crate::db::{MetadataStore, TestDatabaseTarget};
use crate::job_trace::test_support::queued_by;
use scope_domain::{
    account::UserAccount,
    dependency_analysis::{
        DependencyCheckStatus, DependencyCrossingSeverity, DependencyEdge, DependencyEdgeKind,
        DependencyFinding,
    },
    repo_config::RepoConfigFileRule,
    repository::{RepoLifecycleState, Repository, git::GitHead},
    views::ViewId,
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
        ViewId::parse("public").unwrap(),
        "repoi_dependency_test",
    )
    .unwrap();
    repository.record.lifecycle_state = RepoLifecycleState::Ready;
    repository.git_head = Some(GitHead::new("a".repeat(40), 1, 1));
    repository.repo_config.files.rules.push(RepoConfigFileRule {
        path: "/private.ts".into(),
        view: ViewId::parse("private").unwrap(),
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

async fn read_report(store: &MetadataStore) -> scope_domain::dependency_analysis::DependencyCheck {
    store
        .repositories()
        .dependency_check("dependency-owner", "repo", "dependency-owner-id")
        .await
        .unwrap()
        .unwrap()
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
    assert!(initial.reusable_analysis.is_none());
    assert_eq!(
        store
            .jobs()
            .complete_dependency_analysis_claim(&initial, output(), NOW + 1)
            .await
            .unwrap(),
        DependencyCompletion::Completed
    );
    let current = read_report(&store).await;
    assert_eq!(current.status, DependencyCheckStatus::Ready);
    assert_eq!(
        current.report.unwrap().findings,
        vec![DependencyFinding {
            source_path: "public.ts".into(),
            target_path: "private.ts".into(),
            source_label: ViewId::parse("public").unwrap(),
            target_label: ViewId::parse("private").unwrap(),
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
    assert!(old_policy.reusable_analysis.is_some());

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
    let updating = read_report(&store).await;
    assert_eq!(updating.status, DependencyCheckStatus::Updating);
    assert_eq!(updating.report.unwrap().findings.len(), 1);

    let current_policy = claim_job(&store, "worker-b", NOW + 3, 30).await.unwrap();
    assert!(current_policy.reusable_analysis.is_some());
    assert_eq!(
        store
            .jobs()
            .complete_reused_dependency_analysis_claim(&current_policy, NOW + 4)
            .await
            .unwrap(),
        DependencyCompletion::Completed
    );
    let refreshed = read_report(&store).await;
    assert_eq!(refreshed.status, DependencyCheckStatus::Ready);
    assert!(refreshed.report.unwrap().findings.is_empty());
}

#[tokio::test]
async fn changes_outside_content_keep_the_report_current() {
    let store = seeded_store().await;
    let initial = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    store
        .jobs()
        .complete_dependency_analysis_claim(&initial, output(), NOW + 1)
        .await
        .unwrap();
    store
        .repositories()
        .mutate_repository_for_tests(REPO_ID, Repository::bump_change_version)
        .await
        .unwrap();
    assert_eq!(
        read_report(&store).await.status,
        DependencyCheckStatus::Ready
    );
    assert!(claim_job(&store, "worker-b", NOW + 2, 30).await.is_none());
}

#[tokio::test]
async fn failed_refresh_retains_the_previous_report() {
    let store = seeded_store().await;
    let initial = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    store
        .jobs()
        .complete_dependency_analysis_claim(&initial, output(), NOW + 1)
        .await
        .unwrap();
    store
        .repositories()
        .mutate_repository_for_tests(REPO_ID, Repository::bump_content_version)
        .await
        .unwrap();
    let updating = read_report(&store).await;
    assert_eq!(updating.status, DependencyCheckStatus::Updating);
    assert_eq!(
        updating.report.as_ref().unwrap().commit_oid,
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

    let failed = read_report(&store).await;
    assert_eq!(failed.status, DependencyCheckStatus::Failed);
    assert_eq!(failed.error.as_deref(), Some("reader failed"));
    assert_eq!(failed.report, updating.report);
}

#[tokio::test]
async fn expired_completion_is_rejected_and_failure_uses_backoff() {
    let store = seeded_store().await;
    let expired = schedule_and_claim(&store, "worker-a", NOW, 5).await;
    assert_eq!(
        store
            .jobs()
            .complete_dependency_analysis_claim(&expired, output(), NOW + 5)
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
    let failed = read_report(&store).await;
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
        read_report(&store).await.status,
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
            .complete_dependency_analysis_claim(&old, output(), NOW + 2)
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
        .complete_dependency_analysis_claim(&claim, output(), NOW + 3)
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
    assert!(content_update.reusable_analysis.is_none());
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
async fn dependency_check_ignores_reports_from_older_analyzer_versions() {
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

    let store = seeded_store().await;
    store
        .db
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO scope_dependency_reports (
                repo_id,
                incarnation_id,
                repo_version,
                head_oid,
                analyzer_version,
                report,
                completed_at_unix
            ) VALUES ($1, $2, $3, $4, $5, $6, $7)",
            [
                REPO_ID.into(),
                "repoi_dependency_test".into(),
                1_i64.into(),
                "a".repeat(40).into(),
                "oxc_parser@0.155.0+oxc_resolver@11.24.3+scope-5".into(),
                serde_json::json!({
                    "commit_oid": "a".repeat(40),
                    "analyzer_version": "oxc_parser@0.155.0+oxc_resolver@11.24.3+scope-5",
                    "public_file_count": 1,
                    "analyzed_file_count": 1,
                    "unsupported_files": [],
                    "findings": [],
                    "gaps": []
                })
                .into(),
                (NOW as i64).into(),
            ],
        ))
        .await
        .unwrap();

    let check = read_report(&store).await;
    assert_eq!(check.status, DependencyCheckStatus::Pending);
    assert!(check.report.is_none());
    assert!(check.error.is_none());
}
