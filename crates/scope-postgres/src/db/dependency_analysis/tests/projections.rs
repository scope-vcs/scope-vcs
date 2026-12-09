use super::*;
use crate::{
    db::{
        ProjectedViewGraphState, ViewDependencyProjectionRecord, ViewProjectionIdentity,
        ViewProjectionWriteInput,
    },
    error::PostgresErrorKind,
};
use scope_domain::{
    dependency_analysis::{
        ExtractorVersions, ViewManifestEntry, ViewManifestFile, view_manifest_entries,
        view_manifest_hash,
    },
    dependency_graph::DependencyGraph,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::json;
use std::collections::BTreeMap;

const OWNER_ID: &str = "dependency-owner-id";
const INCARNATION: &str = "repoi_dependency_test";

fn public() -> ViewId {
    ViewId::parse("public").unwrap()
}

fn head() -> String {
    "a".repeat(40)
}

fn manifest(salt: &str) -> String {
    view_manifest_hash(
        &public(),
        &[ViewManifestEntry {
            path: "public.ts",
            git_oid: salt,
            git_file_mode: "100644",
        }],
    )
}

fn public_graph() -> DependencyGraph {
    let mut output = output();
    output.analyzed_files = vec!["public.ts".into()];
    output.edges.clear();
    DependencyGraph::from_analysis(&StoredDependencyAnalysis::from_output(head(), output).unwrap())
}

fn input(
    status: DependencyCheckStatus,
    graph: Option<DependencyGraph>,
    manifest: String,
) -> ViewProjectionWriteInput {
    ViewProjectionWriteInput {
        repo_id: REPO_ID.into(),
        incarnation_id: INCARNATION.into(),
        repo_version: 1,
        head_oid: head(),
        view_id: public(),
        view_manifest_hash: manifest,
        extractor_versions_key: ExtractorVersions::js_ts_default().canonical_key(),
        status,
        terminal_failure: false,
        error: None,
        graph,
    }
}

async fn save(store: &MetadataStore, input: ViewProjectionWriteInput) -> DependencyCompletion {
    store
        .jobs()
        .save_view_dependency_projection(input, NOW)
        .await
        .unwrap()
}

async fn records(store: &MetadataStore) -> Vec<ViewDependencyProjectionRecord> {
    store
        .repositories()
        .maintainer_view_dependency_projections("dependency-owner", "repo", OWNER_ID)
        .await
        .unwrap()
        .unwrap()
        .1
}

async fn projected(
    store: &MetadataStore,
    viewer: Option<&str>,
    view: Option<&ViewId>,
) -> Result<Option<ProjectedViewGraphState>, crate::error::PostgresError> {
    store
        .repositories()
        .projected_view_dependency_graph_state("dependency-owner", "repo", viewer, view, None)
        .await
}

async fn graph_rows(store: &MetadataStore) -> Vec<(String, String)> {
    store
        .db
        .query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT view_id, view_manifest_hash FROM scope_dependency_graphs
             WHERE repo_id = $1 ORDER BY view_id, view_manifest_hash",
            [REPO_ID.into()],
        ))
        .await
        .unwrap()
        .iter()
        .map(|row| {
            (
                row.try_get("", "view_id").unwrap(),
                row.try_get("", "view_manifest_hash").unwrap(),
            )
        })
        .collect()
}

async fn job_status(store: &MetadataStore) -> (String, Option<String>) {
    let row = store
        .db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT status, last_error FROM scope_dependency_view_jobs
             WHERE repo_id = $1 AND view_id = 'public'",
            [REPO_ID.into()],
        ))
        .await
        .unwrap()
        .unwrap();
    (
        row.try_get("", "status").unwrap(),
        row.try_get("", "last_error").unwrap(),
    )
}

#[tokio::test]
async fn view_projections_move_from_pending_to_ready_and_stay_retained_while_updating() {
    let store = seeded_store().await;
    assert_eq!(
        records(&store).await,
        [ViewDependencyProjectionRecord {
            view_id: public(),
            status: DependencyCheckStatus::Pending,
            view_manifest_hash: None,
            graph_key: None,
            error: None,
        }]
    );
    assert_eq!(
        save(
            &store,
            input(DependencyCheckStatus::Pending, None, manifest("1"))
        )
        .await,
        DependencyCompletion::Completed
    );
    assert_eq!(
        records(&store).await[0].status,
        DependencyCheckStatus::Pending
    );
    save(
        &store,
        input(
            DependencyCheckStatus::Ready,
            Some(public_graph()),
            manifest("1"),
        ),
    )
    .await;
    let ready = records(&store).await.remove(0);
    assert_eq!(ready.status, DependencyCheckStatus::Ready);
    assert_eq!(ready.view_manifest_hash, Some(manifest("1")));
    let key = ready.graph_key.unwrap();
    assert_eq!(
        key,
        DependencyGraphCacheKey {
            repo_id: REPO_ID.into(),
            incarnation_id: INCARNATION.into(),
            view_id: "public".into(),
            view_manifest_hash: manifest("1"),
            extractor_versions_key: ExtractorVersions::js_ts_default().canonical_key(),
            head_oid: head(),
        }
    );
    assert_eq!(
        store
            .repositories()
            .load_dependency_graph(&key)
            .await
            .unwrap(),
        Some(public_graph())
    );

    save(
        &store,
        input(
            DependencyCheckStatus::Ready,
            Some(public_graph()),
            manifest("2"),
        ),
    )
    .await;
    assert_eq!(graph_rows(&store).await, [("public".into(), manifest("2"))]);

    store
        .repositories()
        .mutate_repository_for_tests(REPO_ID, Repository::bump_content_version)
        .await
        .unwrap();
    let updating = records(&store).await.remove(0);
    assert_eq!(updating.status, DependencyCheckStatus::Updating);
    assert!(updating.graph_key.is_some());
    assert_eq!(
        save(
            &store,
            input(
                DependencyCheckStatus::Ready,
                Some(public_graph()),
                manifest("3")
            ),
        )
        .await,
        DependencyCompletion::Stale
    );
    assert_eq!(graph_rows(&store).await, [("public".into(), manifest("2"))]);
}

#[tokio::test]
async fn failed_view_projections_keep_their_graph_and_record_terminal_failures() {
    let store = seeded_store().await;
    save(
        &store,
        input(
            DependencyCheckStatus::Ready,
            Some(public_graph()),
            manifest("1"),
        ),
    )
    .await;
    let mut failed = input(DependencyCheckStatus::Failed, None, manifest("2"));
    failed.error = Some("  resolver crashed  ".into());
    save(&store, failed.clone()).await;
    assert_eq!(
        job_status(&store).await,
        ("failed".into(), Some("resolver crashed".into()))
    );
    let record = records(&store).await.remove(0);
    assert_eq!(record.status, DependencyCheckStatus::Failed);
    assert_eq!(record.error.as_deref(), Some("resolver crashed"));
    assert_eq!(record.graph_key.unwrap().view_manifest_hash, manifest("1"));

    failed.terminal_failure = true;
    failed.error = None;
    save(&store, failed).await;
    assert_eq!(
        job_status(&store).await,
        (
            "terminal_failure".into(),
            Some("dependency analysis failed without a diagnostic".into())
        )
    );
}

async fn reusable(
    store: &MetadataStore,
    view_manifest_hash: &str,
    extractors: ExtractorVersions,
) -> Option<DependencyGraph> {
    store
        .jobs()
        .reusable_view_projection(ViewProjectionIdentity {
            repo_id: REPO_ID,
            incarnation_id: INCARNATION,
            view_id: &public(),
            view_manifest_hash,
            extractor_versions_key: &extractors.canonical_key(),
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn only_a_settled_projection_with_the_same_manifest_and_extractors_is_reusable() {
    let store = seeded_store().await;
    let js_ts = ExtractorVersions::js_ts_default;
    assert_eq!(reusable(&store, &manifest("1"), js_ts()).await, None);

    save(
        &store,
        input(
            DependencyCheckStatus::Ready,
            Some(public_graph()),
            manifest("1"),
        ),
    )
    .await;
    assert_eq!(
        reusable(&store, &manifest("1"), js_ts()).await,
        Some(public_graph())
    );
    assert_eq!(reusable(&store, &manifest("2"), js_ts()).await, None);
    assert_eq!(
        reusable(
            &store,
            &manifest("1"),
            ExtractorVersions::polyglot_default()
        )
        .await,
        None
    );

    let mut failed = input(DependencyCheckStatus::Failed, None, manifest("1"));
    failed.error = Some("resolver crashed".into());
    save(&store, failed).await;
    assert_eq!(reusable(&store, &manifest("1"), js_ts()).await, None);
}

#[tokio::test]
async fn inconsistent_view_projection_writes_are_rejected() {
    let store = seeded_store().await;
    let mut terminal_ready = input(
        DependencyCheckStatus::Ready,
        Some(public_graph()),
        manifest("1"),
    );
    terminal_ready.terminal_failure = true;
    let mut erroring_pending = input(DependencyCheckStatus::Pending, None, manifest("1"));
    erroring_pending.error = Some("boom".into());
    let mut full_view = input(DependencyCheckStatus::Pending, None, manifest("1"));
    full_view.view_id = ViewId::parse("private").unwrap();
    let mut wrong_head = input(
        DependencyCheckStatus::Ready,
        Some(public_graph()),
        manifest("1"),
    );
    wrong_head.head_oid = "b".repeat(40);
    for invalid in [
        input(DependencyCheckStatus::Ready, None, manifest("1")),
        input(
            DependencyCheckStatus::Failed,
            Some(public_graph()),
            manifest("1"),
        ),
        terminal_ready,
        erroring_pending,
        full_view,
        wrong_head,
    ] {
        assert!(
            store
                .jobs()
                .save_view_dependency_projection(invalid.clone(), NOW)
                .await
                .is_err(),
            "{invalid:?}"
        );
    }
    let mut other_incarnation = input(DependencyCheckStatus::Pending, None, manifest("1"));
    other_incarnation.incarnation_id = "repoi_dependency_recreated".into();
    assert_eq!(
        save(&store, other_incarnation).await,
        DependencyCompletion::Stale
    );
    let mut removed_view = input(DependencyCheckStatus::Pending, None, manifest("1"));
    removed_view.view_id = ViewId::parse("partners").unwrap();
    assert_eq!(
        save(&store, removed_view).await,
        DependencyCompletion::Stale
    );
    assert!(graph_rows(&store).await.is_empty());
}

#[tokio::test]
async fn blob_extractions_are_cached_per_incarnation_and_extractor_version() {
    let store = seeded_store().await;
    let jobs = store.jobs();
    let oids = ["b".repeat(40), "c".repeat(40), "d".repeat(40)];
    jobs.save_blob_extractions(
        REPO_ID,
        INCARNATION,
        "js-ts@1",
        &[
            (oids[0].clone(), json!({"imports": ["./a"]})),
            (oids[1].clone(), json!({"imports": []})),
            (oids[0].clone(), json!({"imports": ["./b"]})),
        ],
        NOW,
    )
    .await
    .unwrap();
    jobs.save_blob_extractions(
        REPO_ID,
        "repoi_dependency_recreated",
        "js-ts@1",
        &[(oids[2].clone(), json!({"imports": ["./stale"]}))],
        NOW,
    )
    .await
    .unwrap();
    jobs.save_blob_extractions(
        REPO_ID,
        INCARNATION,
        "js-ts@1",
        &[(oids[1].clone(), json!({"imports": ["./c"]}))],
        NOW + 1,
    )
    .await
    .unwrap();
    assert_eq!(
        jobs.load_blob_extractions(REPO_ID, INCARNATION, "js-ts@1", &oids)
            .await
            .unwrap(),
        BTreeMap::from([
            (oids[0].clone(), json!({"imports": ["./b"]})),
            (oids[1].clone(), json!({"imports": ["./c"]})),
        ])
    );
    assert!(
        jobs.load_blob_extractions(REPO_ID, INCARNATION, "js-ts@2", &oids)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        jobs.load_blob_extractions(REPO_ID, "repoi_dependency_recreated", "js-ts@1", &oids)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        jobs.load_blob_extractions(REPO_ID, INCARNATION, "js-ts@1", &[])
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        jobs.save_blob_extractions(
            REPO_ID,
            INCARNATION,
            "js-ts@1",
            &[(" ".into(), json!({}))],
            NOW
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn projected_view_state_reads_only_the_viewers_own_view() {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    let mut repository = repository();
    let commit = crate::db::test_support::fixtures::canonical_commit(
        OWNER_ID,
        0,
        "/public.ts",
        ZoneId::parse("public").unwrap(),
    );
    let change = &commit.changes[0];
    repository
        .live_files
        .insert(change.path.clone(), change.new_content.clone().unwrap());
    repository.graph.commits.push(commit);
    store
        .repositories()
        .replace_repository_for_tests(repository)
        .await
        .unwrap();
    store
        .admin()
        .seed_native_live_path_for_tests(REPO_ID, "public", "/public.ts")
        .await
        .unwrap();
    let claim = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    assert_eq!(claim.files.len(), 1);
    store
        .jobs()
        .complete_dependency_analysis_claim(&claim, expected_graph(&claim.head_oid), NOW + 1)
        .await
        .unwrap();
    assert_eq!(
        projected(&store, None, None).await.unwrap(),
        Some(ProjectedViewGraphState {
            view_id: public(),
            status: DependencyCheckStatus::Pending,
            error: None,
            graph_key: None,
        })
    );
    let private = ViewId::parse("private").unwrap();
    assert_eq!(
        projected(&store, None, Some(&private))
            .await
            .unwrap_err()
            .kind,
        PostgresErrorKind::PermissionDenied
    );

    save(
        &store,
        input(
            DependencyCheckStatus::Ready,
            Some(public_graph()),
            manifest("1"),
        ),
    )
    .await;
    assert_eq!(
        projected(&store, None, None).await.unwrap(),
        Some(ProjectedViewGraphState {
            view_id: public(),
            status: DependencyCheckStatus::Pending,
            error: None,
            graph_key: None,
        })
    );

    let current_manifest = view_manifest_hash(
        &public(),
        &view_manifest_entries(
            &super::repository().repo_config,
            &public(),
            claim.files.iter().map(|file| ViewManifestFile {
                path: &file.path,
                git_oid: &file.blob.git_oid,
                git_file_mode: &file.blob.git_file_mode,
            }),
        ),
    );
    save(
        &store,
        input(
            DependencyCheckStatus::Ready,
            Some(public_graph()),
            current_manifest,
        ),
    )
    .await;
    let anonymous = projected(&store, None, None).await.unwrap().unwrap();
    assert_eq!(anonymous.status, DependencyCheckStatus::Ready);
    let key = anonymous.graph_key.unwrap();
    assert_eq!(key.view_id, "public");
    assert_eq!(
        store
            .repositories()
            .load_dependency_graph(&key)
            .await
            .unwrap(),
        Some(public_graph())
    );
    for (path, readable) in [("/public.ts", true), ("/missing.ts", false)] {
        let path = ScopePath::parse(path).unwrap();
        assert_eq!(
            store
                .repositories()
                .projected_view_dependency_graph_state(
                    "dependency-owner",
                    "repo",
                    None,
                    None,
                    Some(&path)
                )
                .await
                .unwrap()
                .is_some(),
            readable,
            "{path:?}"
        );
    }

    let owner_full = projected(&store, Some(OWNER_ID), Some(&private))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(owner_full.view_id, private);
    assert_eq!(owner_full.status, DependencyCheckStatus::Ready);
    assert_eq!(owner_full.graph_key.unwrap().view_id, "private");
    let owner_public = projected(&store, Some(OWNER_ID), Some(&public()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(owner_public.graph_key, Some(key));
}

async fn backfill_at(store: &MetadataStore, now: u64) -> u64 {
    store
        .jobs()
        .enqueue_dependency_analysis_backfill(DEPENDENCY_ANALYZER_VERSION, now, 10)
        .await
        .unwrap()
}

async fn reuse_analysis_at(store: &MetadataStore, now: u64) {
    let claim = claim_job(store, "worker-b", now, 30).await.unwrap();
    assert!(claim.reusable_graph);
    assert_eq!(
        store
            .jobs()
            .complete_reused_dependency_analysis_claim(&claim, now)
            .await
            .unwrap(),
        DependencyCompletion::Completed
    );
}

async fn save_at(store: &MetadataStore, input: ViewProjectionWriteInput, now: u64) {
    assert_eq!(
        store
            .jobs()
            .save_view_dependency_projection(input, now)
            .await
            .unwrap(),
        DependencyCompletion::Completed
    );
}

#[tokio::test]
async fn backfill_retries_missing_and_retryable_view_projections_until_they_settle() {
    let store = seeded_store().await;
    let first = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    store
        .jobs()
        .complete_dependency_analysis_claim(&first, expected_graph(&first.head_oid), NOW)
        .await
        .unwrap();
    let retry = super::backfill::VIEW_PROJECTION_RETRY_SECONDS + 1;

    assert_eq!(backfill_at(&store, NOW).await, 0);
    let missing = NOW + retry;
    assert_eq!(backfill_at(&store, missing).await, 1);
    assert_eq!(backfill_at(&store, missing).await, 0);
    reuse_analysis_at(&store, missing).await;
    let mut retryable = input(DependencyCheckStatus::Failed, None, manifest("1"));
    retryable.error = Some("resolver interrupted".into());
    save_at(&store, retryable.clone(), missing).await;

    assert_eq!(backfill_at(&store, missing + 1).await, 0);
    let failed = missing + retry;
    assert_eq!(backfill_at(&store, failed).await, 1);
    reuse_analysis_at(&store, failed).await;
    let terminal = ViewProjectionWriteInput {
        terminal_failure: true,
        ..retryable
    };
    save_at(&store, terminal, failed).await;

    let settled_terminal = failed + retry;
    assert_eq!(backfill_at(&store, settled_terminal).await, 0);
    save_at(
        &store,
        input(
            DependencyCheckStatus::Ready,
            Some(public_graph()),
            manifest("1"),
        ),
        settled_terminal,
    )
    .await;
    assert_eq!(backfill_at(&store, settled_terminal + retry).await, 0);
}

async fn settled(store: &MetadataStore, head_oid: &str) -> BTreeMap<ViewId, String> {
    store
        .jobs()
        .settled_view_projections(
            REPO_ID,
            INCARNATION,
            1,
            head_oid,
            &ExtractorVersions::js_ts_default().canonical_key(),
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn only_ready_unsupported_or_terminal_projections_of_the_current_revision_are_settled() {
    let store = seeded_store().await;
    save(
        &store,
        input(DependencyCheckStatus::Pending, None, manifest("1")),
    )
    .await;
    assert!(settled(&store, &head()).await.is_empty());
    save(
        &store,
        input(
            DependencyCheckStatus::Ready,
            Some(public_graph()),
            manifest("1"),
        ),
    )
    .await;
    assert_eq!(
        settled(&store, &head()).await,
        BTreeMap::from([(public(), manifest("1"))])
    );
    assert!(settled(&store, &"b".repeat(40)).await.is_empty());
    let mut retryable = input(DependencyCheckStatus::Failed, None, manifest("2"));
    retryable.error = Some("retry".into());
    save(&store, retryable.clone()).await;
    assert!(settled(&store, &head()).await.is_empty());
    save(
        &store,
        ViewProjectionWriteInput {
            terminal_failure: true,
            ..retryable
        },
    )
    .await;
    assert_eq!(
        settled(&store, &head()).await,
        BTreeMap::from([(public(), manifest("2"))])
    );
    save(
        &store,
        input(DependencyCheckStatus::Unsupported, None, manifest("3")),
    )
    .await;
    assert_eq!(
        settled(&store, &head()).await,
        BTreeMap::from([(public(), manifest("3"))])
    );
}

#[tokio::test]
async fn terminal_full_analysis_failure_retries_unsettled_view_projections_without_reclaiming_full_analysis()
 {
    let store = seeded_store().await;
    let claim = schedule_and_claim(&store, "worker-a", NOW, 30).await;
    let retry = super::backfill::VIEW_PROJECTION_RETRY_SECONDS;
    assert!(
        store
            .jobs()
            .fail_dependency_analysis_claim(
                &claim,
                "snapshot too large",
                DependencyFailureKind::Terminal,
                NOW,
            )
            .await
            .unwrap()
    );
    assert!(
        claim_job(&store, "worker-a", NOW + retry, 30)
            .await
            .is_none()
    );
    assert!(
        store
            .jobs()
            .claim_terminal_view_projections(DEPENDENCY_ANALYZER_VERSION, NOW + retry - 1)
            .await
            .unwrap()
            .is_none()
    );
    let retried = store
        .jobs()
        .claim_terminal_view_projections(DEPENDENCY_ANALYZER_VERSION, NOW + retry)
        .await
        .unwrap()
        .expect("missing view projection should be claimed after cooldown");
    assert_eq!(retried.incarnation.repository_id(), REPO_ID);
    assert!(
        store
            .jobs()
            .claim_terminal_view_projections(DEPENDENCY_ANALYZER_VERSION, NOW + retry)
            .await
            .unwrap()
            .is_none(),
        "cooldown should prevent immediate duplicate projection retries"
    );

    let mut failed = input(DependencyCheckStatus::Failed, None, manifest("1"));
    failed.error = Some("transient".into());
    save_at(&store, failed, NOW + retry).await;
    assert!(
        store
            .jobs()
            .claim_terminal_view_projections(DEPENDENCY_ANALYZER_VERSION, NOW + retry * 2 - 1)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .jobs()
            .claim_terminal_view_projections(DEPENDENCY_ANALYZER_VERSION, NOW + retry * 2)
            .await
            .unwrap()
            .is_some()
    );
    save_at(
        &store,
        input(
            DependencyCheckStatus::Ready,
            Some(public_graph()),
            manifest("1"),
        ),
        NOW + retry * 2,
    )
    .await;
    assert!(
        store
            .jobs()
            .claim_terminal_view_projections(DEPENDENCY_ANALYZER_VERSION, NOW + retry * 3)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        claim_job(&store, "worker-a", NOW + retry * 3, 30)
            .await
            .is_none()
    );
}
