use super::*;
use crate::db::{MetadataStore, TestDatabaseTarget, git_segments::register_git_pool_pack};
use crate::error::PostgresErrorKind;
use crate::job_trace::test_support::queued_by;

mod claims;
use scope_domain::repository::git::{
    GitPoolPackOwner, GitPoolPackStorage, GitSegmentRef, GitSegmentUploadState, RequestPackScope,
};

const COMPACTION_REPO_ID: &str = "repo_compaction";

fn main_pack(first_sequence: u64, last_sequence: u64) -> GitPoolPack {
    let segment_id = format!("segment-{first_sequence}-{last_sequence}");
    GitPoolPack {
        id: segment_id.clone(),
        owner: GitPoolPackOwner::Main {
            first_sequence,
            last_sequence,
        },
        head_oid: format!("head-{last_sequence}"),
        prerequisites: (first_sequence > 1)
            .then(|| format!("head-{}", first_sequence - 1))
            .into_iter()
            .collect(),
        storage: GitPoolPackStorage::Segment(GitSegmentRef {
            segment_id,
            sha256: format!("{first_sequence:032x}{last_sequence:032x}"),
            plaintext_bytes: 1,
            encoding_version: 2,
        }),
    }
}

fn frozen_main_pack(first_sequence: u64, last_sequence: u64) -> GitPoolPack {
    let mut pack = main_pack(first_sequence, last_sequence);
    if let GitPoolPackStorage::Segment(segment) = &mut pack.storage {
        segment.plaintext_bytes =
            scope_domain::repository::git_compaction::GIT_COMPACTION_BUCKET_BYTES / 2;
    }
    pack
}

fn replacement_pack(segment_id: &str, digest: char) -> GitPoolPack {
    GitPoolPack {
        id: segment_id.to_string(),
        storage: GitPoolPackStorage::Segment(GitSegmentRef {
            segment_id: segment_id.to_string(),
            sha256: digest.to_string().repeat(64),
            plaintext_bytes: 2,
            encoding_version: 2,
        }),
        ..main_pack(3, 4)
    }
}

fn segment_of(pack: &GitPoolPack) -> &GitSegmentRef {
    pack.storage.segment().unwrap()
}

async fn persist_pack(store: &MetadataStore, repo_id: &str, pack: &GitPoolPack, published: bool) {
    let segment = segment_of(pack);
    let repositories = store.repositories();
    repositories
        .begin_git_segment_upload(
            repo_id,
            &segment.segment_id,
            &format!("git/segments/v2/{repo_id}/{}", segment.segment_id),
            segment.encoding_version,
            1,
        )
        .await
        .unwrap();
    repositories
        .mark_git_segment_upload_ready(segment, 2, 2)
        .await
        .unwrap();
    if published {
        register_git_pool_pack(store.db.as_ref(), repo_id, pack, 3)
            .await
            .unwrap();
    }
}

async fn main_layout(store: &MetadataStore) -> Vec<GitPoolPack> {
    load_main_pool_packs(store.db.as_ref(), COMPACTION_REPO_ID)
        .await
        .unwrap()
}

async fn seed_compaction_repo(store: &MetadataStore) -> [GitPoolPack; 3] {
    store
        .db
        .execute_unprepared(
            r#"
                INSERT INTO scope_users (id, handle, email, email_verified)
                VALUES ('user_compaction', 'compaction', 'compaction@scope.test', TRUE);
                INSERT INTO scope_repositories (
                    id, owner_handle, name, owner_user_id, publication_state,
                    change_version, content_version, repo_config, policy, incarnation_id
                ) VALUES (
                    'repo_compaction', 'compaction', 'repo', 'user_compaction', 'Ready',
                    4, 4,
                    '{"kind":"scope.repo-config","version":5,"zones":["public","private"],"views":[{"id":"public","name":"Public","zones":["public"],"readers":"anyone"},{"id":"private","name":"Private","zones":"all","readers":"assigned"}],"files":{"default":"private","rules":[]},"history":{"rewrites":[]}}'::jsonb,
                    '{"default":"private","rules":[]}'::jsonb,
                    'repoi_compaction_repo'
                );
                INSERT INTO scope_git_heads (
                    repo_id, head_oid, push_sequence, change_version, frontier_digest
                ) VALUES (
                    'repo_compaction', 'head-4', 4, 4, 'manifest-4'
                );
            "#,
        )
        .await
        .unwrap();
    let initial = [frozen_main_pack(1, 2), main_pack(3, 3), main_pack(4, 4)];
    for pack in &initial {
        persist_pack(store, COMPACTION_REPO_ID, pack, true).await;
    }
    initial
}

async fn segment_state(store: &MetadataStore, segment_id: &str) -> GitSegmentUploadState {
    entities::git_segment_upload::Entity::find_by_id(segment_id)
        .one(store.db.as_ref())
        .await
        .unwrap()
        .unwrap()
        .try_into_domain()
        .unwrap()
        .state
}

async fn seed_scheduled_repo(store: &MetadataStore) {
    store
        .db
        .execute_unprepared(
            r#"
                INSERT INTO scope_users (id, handle, email, email_verified)
                VALUES ('scheduler_user', 'scheduler-user', 'scheduler@scope.test', TRUE);
                INSERT INTO scope_repositories (
                    id, owner_handle, name, owner_user_id, publication_state,
                    change_version, content_version, repo_config, policy, incarnation_id
                ) VALUES (
                    'scheduler/repo', 'scheduler-user', 'repo', 'scheduler_user', 'Ready',
                    1, 1,
                    '{"kind":"scope.repo-config","version":5,"zones":["public","private"],"views":[{"id":"public","name":"Public","zones":["public"],"readers":"anyone"},{"id":"private","name":"Private","zones":"all","readers":"assigned"}],"files":{"default":"private","rules":[]},"history":{"rewrites":[]}}'::jsonb,
                    '{"default":"private","rules":[]}'::jsonb,
                    'repoi_scheduler_repo'
                );
            "#,
        )
        .await
        .unwrap();
    persist_pack(store, "scheduler/repo", &main_pack(1, 1), true).await;
}

#[tokio::test]
async fn lease_reclaim_rejects_the_old_workers_completion() {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    seed_scheduled_repo(&store).await;
    schedule_git_compaction(store.db.as_ref(), "scheduler/repo", 10)
        .await
        .unwrap();

    let first = store
        .jobs()
        .claim_git_compaction("worker-a", u64::MAX, 10, 10)
        .await
        .unwrap()
        .unwrap();
    assert!(
        store
            .jobs()
            .claim_git_compaction("worker-b", u64::MAX, 10, 10)
            .await
            .unwrap()
            .is_none()
    );
    let reclaimed = store
        .jobs()
        .claim_git_compaction("worker-b", u64::MAX, 21, 10)
        .await
        .unwrap()
        .unwrap();

    store
        .jobs()
        .complete_git_compaction_claim(&first, 22)
        .await
        .unwrap();
    let job = entities::git_compaction_job::Entity::find_by_id("scheduler/repo")
        .one(store.db.as_ref())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(job.lease_owner.as_deref(), Some("worker-b"));

    store
        .jobs()
        .complete_git_compaction_claim(&reclaimed, 22)
        .await
        .unwrap();
    assert!(
        entities::git_compaction_job::Entity::find_by_id("scheduler/repo")
            .one(store.db.as_ref())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn lease_renewal_prevents_reclaim_until_the_extended_expiry() {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    seed_scheduled_repo(&store).await;
    schedule_git_compaction(store.db.as_ref(), "scheduler/repo", 10)
        .await
        .unwrap();

    let claim = store
        .jobs()
        .claim_git_compaction("worker-a", u64::MAX, 10, 10)
        .await
        .unwrap()
        .unwrap();
    assert!(
        store
            .jobs()
            .renew_git_compaction_claim(&claim, 15, 10)
            .await
            .unwrap()
    );
    assert!(
        store
            .jobs()
            .claim_git_compaction("worker-b", u64::MAX, 21, 10)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .jobs()
            .claim_git_compaction("worker-b", u64::MAX, 25, 10)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        !store
            .jobs()
            .renew_git_compaction_claim(&claim, 26, 10)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn push_scheduled_during_a_claim_survives_completion() {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    seed_scheduled_repo(&store).await;
    schedule_git_compaction(store.db.as_ref(), "scheduler/repo", 10)
        .await
        .unwrap();
    let first = store
        .jobs()
        .claim_git_compaction("worker-a", u64::MAX, 10, 30)
        .await
        .unwrap()
        .unwrap();

    schedule_git_compaction(store.db.as_ref(), "scheduler/repo", 11)
        .await
        .unwrap();
    store
        .jobs()
        .complete_git_compaction_claim(&first, 12)
        .await
        .unwrap();

    let next = store
        .jobs()
        .claim_git_compaction("worker-b", u64::MAX, 12, 30)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next.generation, 2);
}

#[tokio::test]
async fn new_push_does_not_bypass_a_failed_compactions_backoff() {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    seed_scheduled_repo(&store).await;
    schedule_git_compaction(store.db.as_ref(), "scheduler/repo", 10)
        .await
        .unwrap();
    let failed = store
        .jobs()
        .claim_git_compaction("worker-a", u64::MAX, 10, 30)
        .await
        .unwrap()
        .unwrap();
    store
        .jobs()
        .fail_git_compaction_claim(&failed, "bounded failure", 10)
        .await
        .unwrap();

    schedule_git_compaction(store.db.as_ref(), "scheduler/repo", 11)
        .await
        .unwrap();
    assert!(
        store
            .jobs()
            .claim_git_compaction("worker-b", u64::MAX, 14, 30)
            .await
            .unwrap()
            .is_none()
    );
    let retry = store
        .jobs()
        .claim_git_compaction("worker-b", u64::MAX, 15, 30)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(retry.generation, 2);
    assert_eq!(retry.attempts, 1);
}

#[tokio::test]
async fn compaction_replaces_packs_after_a_frozen_base_and_preserves_both_sides() {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    let initial = seed_compaction_repo(&store).await;

    schedule_git_compaction(store.db.as_ref(), COMPACTION_REPO_ID, 10)
        .await
        .unwrap();
    let claim = store
        .jobs()
        .claim_git_compaction("worker-a", u64::MAX, 10, 60)
        .await
        .unwrap()
        .unwrap();
    let candidate = claim.candidate.unwrap();
    assert_eq!(
        candidate.incarnation,
        RepositoryIncarnation::new(COMPACTION_REPO_ID, "repoi_compaction_repo").unwrap()
    );
    assert_eq!(
        candidate
            .plan
            .selected_packs()
            .iter()
            .map(|pack| pack.owner.main_sequences().unwrap())
            .collect::<Vec<_>>(),
        [(3, 3), (4, 4)]
    );
    let appended = main_pack(5, 5);
    persist_pack(&store, COMPACTION_REPO_ID, &appended, true).await;
    store
        .db
        .execute_unprepared(
            "UPDATE scope_git_heads
             SET head_oid = 'head-5', push_sequence = 5, change_version = 5
             WHERE repo_id = 'repo_compaction'",
        )
        .await
        .unwrap();

    let replacement = main_pack(3, 4);
    persist_pack(&store, COMPACTION_REPO_ID, &replacement, false).await;
    let applied = store
        .jobs()
        .replace_pool_packs_with_compaction(
            COMPACTION_REPO_ID,
            &candidate.plan,
            replacement.clone(),
            10,
        )
        .await
        .unwrap();
    assert!(applied);

    let layout = main_layout(&store).await;
    assert_eq!(
        layout,
        [initial[0].clone(), replacement.clone(), appended.clone()]
    );
    assert_eq!(
        segment_state(&store, &initial[0].id).await,
        GitSegmentUploadState::Published
    );
    for selected in &initial[1..] {
        assert_eq!(
            segment_state(&store, &selected.id).await,
            GitSegmentUploadState::Deleting
        );
    }
    assert_eq!(
        segment_state(&store, &replacement.id).await,
        GitSegmentUploadState::Published
    );
    assert_eq!(
        segment_state(&store, &appended.id).await,
        GitSegmentUploadState::Published
    );
    let head = entities::git_head::Entity::find_by_id(COMPACTION_REPO_ID)
        .one(store.db.as_ref())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(head.push_sequence, 5);
    assert_eq!(head.head_oid, "head-5");
    assert_eq!(head.change_version, 5);
    assert_eq!(head.frontier_digest, "manifest-4");
}

#[tokio::test]
async fn stale_claim_retires_its_unused_replacement_and_preserves_the_winning_compaction() {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    let initial = seed_compaction_repo(&store).await;
    schedule_git_compaction(store.db.as_ref(), COMPACTION_REPO_ID, 10)
        .await
        .unwrap();
    let stale_plan = store
        .jobs()
        .claim_git_compaction("worker-a", u64::MAX, 10, 60)
        .await
        .unwrap()
        .unwrap()
        .candidate
        .unwrap()
        .plan;

    let winning_replacement = replacement_pack("segment-winning-3-4", 'a');
    persist_pack(&store, COMPACTION_REPO_ID, &winning_replacement, false).await;
    assert!(
        store
            .jobs()
            .replace_pool_packs_with_compaction(
                COMPACTION_REPO_ID,
                &stale_plan,
                winning_replacement.clone(),
                11,
            )
            .await
            .unwrap()
    );
    let winning_layout = main_layout(&store).await;
    let winning_head = entities::git_head::Entity::find_by_id(COMPACTION_REPO_ID)
        .one(store.db.as_ref())
        .await
        .unwrap()
        .unwrap();

    let stale_replacement = replacement_pack("segment-stale-3-4", 'b');
    persist_pack(&store, COMPACTION_REPO_ID, &stale_replacement, false).await;
    assert!(
        !store
            .jobs()
            .replace_pool_packs_with_compaction(
                COMPACTION_REPO_ID,
                &stale_plan,
                stale_replacement.clone(),
                12,
            )
            .await
            .unwrap()
    );

    assert_eq!(main_layout(&store).await, winning_layout);
    let head = entities::git_head::Entity::find_by_id(COMPACTION_REPO_ID)
        .one(store.db.as_ref())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(head, winning_head);
    assert_eq!(
        segment_state(&store, &stale_replacement.id).await,
        GitSegmentUploadState::Deleting
    );
    assert_eq!(
        segment_state(&store, &winning_replacement.id).await,
        GitSegmentUploadState::Published
    );
    assert_eq!(
        segment_state(&store, &initial[0].id).await,
        GitSegmentUploadState::Published
    );
}

#[tokio::test]
async fn stale_claim_rejects_selected_segment_metadata_drift() {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    let initial = seed_compaction_repo(&store).await;
    schedule_git_compaction(store.db.as_ref(), COMPACTION_REPO_ID, 10)
        .await
        .unwrap();
    let stale_plan = store
        .jobs()
        .claim_git_compaction("worker-a", u64::MAX, 10, 60)
        .await
        .unwrap()
        .unwrap()
        .candidate
        .unwrap()
        .plan;

    store
        .db
        .execute_unprepared(
            "UPDATE scope_git_pool_packs
             SET segment_plaintext_bytes = segment_plaintext_bytes + 1
             WHERE id = 'segment-3-3'",
        )
        .await
        .unwrap();
    let current_layout = main_layout(&store).await;
    GitCompactionPlan::select_main(&current_layout, u64::MAX).unwrap();
    assert_eq!(
        current_layout
            .iter()
            .map(|pack| pack.owner.main_sequences().unwrap())
            .collect::<Vec<_>>(),
        [(1, 2), (3, 3), (4, 4)]
    );
    assert_eq!(
        current_layout[1].storage.stored_bytes(),
        initial[1].storage.stored_bytes() + 1
    );
    let current_head = entities::git_head::Entity::find_by_id(COMPACTION_REPO_ID)
        .one(store.db.as_ref())
        .await
        .unwrap()
        .unwrap();

    let unused_replacement = replacement_pack("segment-metadata-stale-3-4", 'c');
    persist_pack(&store, COMPACTION_REPO_ID, &unused_replacement, false).await;
    assert!(
        !store
            .jobs()
            .replace_pool_packs_with_compaction(
                COMPACTION_REPO_ID,
                &stale_plan,
                unused_replacement.clone(),
                12,
            )
            .await
            .unwrap()
    );

    assert_eq!(main_layout(&store).await, current_layout);
    assert_eq!(
        entities::git_head::Entity::find_by_id(COMPACTION_REPO_ID)
            .one(store.db.as_ref())
            .await
            .unwrap()
            .unwrap(),
        current_head
    );
    assert_eq!(
        segment_state(&store, &unused_replacement.id).await,
        GitSegmentUploadState::Deleting
    );
    for selected in &initial[1..] {
        assert_eq!(
            segment_state(&store, &selected.id).await,
            GitSegmentUploadState::Published
        );
    }
}

#[tokio::test]
async fn adapter_preserves_compaction_validation_diagnostics() {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    let error = store
        .jobs()
        .claim_git_compaction("worker-a", u64::MAX, 10, 0)
        .await
        .unwrap_err();
    assert_eq!(error.kind, PostgresErrorKind::Internal);
    assert_eq!(
        error.message,
        "Git compaction lease must be greater than zero"
    );

    seed_compaction_repo(&store).await;
    schedule_git_compaction(store.db.as_ref(), COMPACTION_REPO_ID, 10)
        .await
        .unwrap();
    let plan = store
        .jobs()
        .claim_git_compaction("worker-a", u64::MAX, 10, 60)
        .await
        .unwrap()
        .unwrap()
        .candidate
        .unwrap()
        .plan;
    let wrong_head = GitPoolPack {
        head_oid: "wrong-head".to_string(),
        ..main_pack(3, 4)
    };
    let error = store
        .jobs()
        .replace_pool_packs_with_compaction(COMPACTION_REPO_ID, &plan, wrong_head, 11)
        .await
        .unwrap_err();
    assert_eq!(error.kind, PostgresErrorKind::Internal);
    assert_eq!(
        error.message,
        "Git compaction replacement must cover exactly the selected packs"
    );
}

#[tokio::test]
async fn a_claim_carries_the_latest_traced_schedule() {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    seed_scheduled_repo(&store).await;
    for (traceparent, now_unix) in [
        (Some("trace-first"), 10),
        (Some("trace-latest"), 11),
        (None, 12),
    ] {
        let schedule = schedule_git_compaction(store.db.as_ref(), "scheduler/repo", now_unix);
        match traceparent {
            Some(traceparent) => queued_by(traceparent, schedule).await,
            None => schedule.await,
        }
        .unwrap();
    }

    let claim = store
        .jobs()
        .claim_git_compaction("worker-a", u64::MAX, 20, 10)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(
        claim.queued_trace,
        QueuedTrace::from_column(Some("trace-latest".into()))
    );
}

const REQUEST_ID: &str = "req_compaction";

fn request_pack(revision: u64) -> GitPoolPack {
    let segment_id = format!("request-segment-{revision}");
    let mut prerequisites = vec!["head-1".to_string()];
    if revision > 1 {
        prerequisites.push(format!("rev-{}", revision - 1));
    }
    GitPoolPack {
        id: format!("request-pack-{revision}"),
        owner: GitPoolPackOwner::Request {
            request_id: REQUEST_ID.to_string(),
            scope: RequestPackScope::Full,
            earlier_heads: Vec::new(),
        },
        head_oid: format!("rev-{revision}"),
        prerequisites,
        storage: GitPoolPackStorage::Segment(GitSegmentRef {
            segment_id,
            sha256: format!("{revision:064x}"),
            plaintext_bytes: 1,
            encoding_version: 2,
        }),
    }
}

async fn seed_request_chain(store: &MetadataStore, revisions: u64) -> Vec<GitPoolPack> {
    seed_scheduled_repo(store).await;
    store
        .db
        .execute_unprepared(
            "INSERT INTO scope_requests (
                id, repo_id, name, author_user_id, author_role, audience,
                base_kind, review_base_oid, base_version, stack_status, stack_depth,
                main_ancestor_oid, head_oid, title, description_markdown, activity_version,
                created_at_unix, updated_at_unix
             ) VALUES ('req_compaction', 'scheduler/repo', 'compaction', 'scheduler_user',
                 'Owner', 'private', 'Main', 'head-1', 1, 'main', 1,
                 'head-1', 'rev-1', 'compaction', '', 1, 1, 1)",
        )
        .await
        .unwrap();
    let mut packs = Vec::new();
    for revision in 1..=revisions {
        let pack = request_pack(revision);
        persist_pack(store, "scheduler/repo", &pack, true).await;
        packs.push(pack);
    }
    packs
}

async fn request_layout(store: &MetadataStore) -> Vec<GitPoolPack> {
    load_request_pool_packs(
        store.db.as_ref(),
        "scheduler/repo",
        REQUEST_ID,
        &RequestPackScope::Full,
    )
    .await
    .unwrap()
}

async fn ready_replacement(
    store: &MetadataStore,
    plan: &GitCompactionPlan,
    id: &str,
) -> GitPoolPack {
    let segment = GitSegmentRef {
        segment_id: id.to_string(),
        sha256: "c".repeat(64),
        plaintext_bytes: 10,
        encoding_version: 2,
    };
    let replacement = plan.replacement(segment).unwrap();
    persist_pack(store, "scheduler/repo", &replacement, false).await;
    replacement
}

#[tokio::test]
async fn a_long_request_chain_compacts_into_one_pack_without_losing_a_concurrent_revision() {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    let initial = seed_request_chain(&store, 10).await;
    schedule_git_compaction(store.db.as_ref(), "scheduler/repo", 10)
        .await
        .unwrap();
    let claim = store
        .jobs()
        .claim_git_compaction("worker-a", u64::MAX, 10, 60)
        .await
        .unwrap()
        .unwrap();
    let plan = claim.candidate.as_ref().unwrap().plan.clone();
    assert_eq!(plan.selected_packs(), initial.as_slice());

    let concurrent = request_pack(11);
    persist_pack(&store, "scheduler/repo", &concurrent, true).await;
    store
        .db
        .execute_unprepared(
            "INSERT INTO scope_requests (
                id, repo_id, name, author_user_id, author_role, audience,
                base_kind, review_base_oid, base_version, stack_status, stack_depth,
                main_ancestor_oid, head_oid, title, description_markdown, activity_version,
                created_at_unix, updated_at_unix
             ) VALUES ('req_child', 'scheduler/repo', 'child', 'scheduler_user',
                 'Owner', 'private', 'Main', 'head-1', 1, 'main', 1,
                 'head-1', 'child-1', 'child', '', 1, 1, 1)",
        )
        .await
        .unwrap();
    let child = GitPoolPack {
        id: "child-pack".to_string(),
        owner: GitPoolPackOwner::Request {
            request_id: "req_child".to_string(),
            scope: RequestPackScope::Full,
            earlier_heads: Vec::new(),
        },
        head_oid: "child-1".to_string(),
        prerequisites: vec!["head-1".to_string(), "rev-4".to_string()],
        storage: GitPoolPackStorage::Inline { sealed: vec![1] },
    };
    register_git_pool_pack(store.db.as_ref(), "scheduler/repo", &child, 11)
        .await
        .unwrap();
    let replacement = ready_replacement(&store, &plan, "request-compacted").await;
    assert!(
        store
            .jobs()
            .replace_pool_packs_with_compaction("scheduler/repo", &plan, replacement.clone(), 11)
            .await
            .unwrap()
    );

    assert_eq!(
        request_layout(&store).await,
        [replacement.clone(), concurrent.clone()]
    );
    for selected in &initial {
        assert_eq!(
            segment_state(&store, &selected.id.replace("pack", "segment")).await,
            GitSegmentUploadState::Deleting
        );
    }
    for live in [&replacement, &concurrent] {
        assert_eq!(
            segment_state(&store, &segment_of(live).segment_id).await,
            GitSegmentUploadState::Published
        );
    }
    let repositories = store.repositories();
    let request_ids = [REQUEST_ID.to_string(), "req_child".to_string()];
    let walked = |heads: Vec<String>| {
        let repositories = &repositories;
        let request_ids = &request_ids;
        async move {
            repositories
                .git_pool_packs_behind("scheduler/repo", request_ids, &heads, 8)
                .await
                .unwrap()
                .into_iter()
                .map(|pack| pack.id)
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(
        walked(vec!["rev-11".to_string()]).await,
        ["request-compacted", "request-pack-11"]
    );
    assert_eq!(
        walked(vec!["rev-4".to_string()]).await,
        ["request-compacted"]
    );
    assert_eq!(
        walked(vec!["child-1".to_string()]).await,
        ["child-pack", "request-compacted"]
    );
    assert_eq!(
        repositories
            .git_pooled_request_heads(
                "scheduler/repo",
                &[(REQUEST_ID.to_string(), "rev-4".to_string())]
            )
            .await
            .unwrap(),
        std::collections::BTreeSet::from([REQUEST_ID.to_string()])
    );

    store
        .jobs()
        .continue_git_compaction_claim(&claim, 12)
        .await
        .unwrap();
    let settled = store
        .jobs()
        .claim_git_compaction("worker-a", u64::MAX, 12, 60)
        .await
        .unwrap()
        .unwrap();
    assert!(settled.candidate.is_none());
    store
        .jobs()
        .complete_git_compaction_claim(&settled, 13)
        .await
        .unwrap();
    assert!(
        store
            .jobs()
            .claim_git_compaction("worker-a", u64::MAX, 13, 60)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_request_compaction_is_stale_once_its_selected_chain_changes() {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    seed_request_chain(&store, 9).await;
    schedule_git_compaction(store.db.as_ref(), "scheduler/repo", 10)
        .await
        .unwrap();
    let plan = store
        .jobs()
        .claim_git_compaction("worker-a", u64::MAX, 10, 60)
        .await
        .unwrap()
        .unwrap()
        .candidate
        .unwrap()
        .plan;
    store
        .db
        .execute_unprepared("DELETE FROM scope_git_pool_packs WHERE id = 'request-pack-3'")
        .await
        .unwrap();
    let current = request_layout(&store).await;

    let replacement = ready_replacement(&store, &plan, "request-stale").await;
    assert!(
        !store
            .jobs()
            .replace_pool_packs_with_compaction("scheduler/repo", &plan, replacement, 11)
            .await
            .unwrap()
    );

    assert_eq!(request_layout(&store).await, current);
    assert_eq!(
        segment_state(&store, "request-stale").await,
        GitSegmentUploadState::Deleting
    );
    assert_eq!(
        segment_state(&store, "request-segment-4").await,
        GitSegmentUploadState::Published
    );
}

#[tokio::test]
async fn a_closed_request_chain_is_never_selected() {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    seed_request_chain(&store, 9).await;
    store
        .db
        .execute_unprepared(
            "UPDATE scope_requests SET submitted_at_unix = 1, closed_at_unix = 1 WHERE id = 'req_compaction'",
        )
        .await
        .unwrap();
    schedule_git_compaction(store.db.as_ref(), "scheduler/repo", 10)
        .await
        .unwrap();
    let claim = store
        .jobs()
        .claim_git_compaction("worker-a", u64::MAX, 10, 60)
        .await
        .unwrap()
        .unwrap();
    assert!(claim.candidate.is_none());
}

#[tokio::test]
async fn a_request_pack_schedules_compaction_only_once_its_chain_exceeds_eight_packs() {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    seed_request_chain(&store, 0).await;
    for revision in 1..=9 {
        store
            .db
            .execute_unprepared(&format!(
                "UPDATE scope_requests SET head_oid = 'rev-{revision}' WHERE id = 'req_compaction'"
            ))
            .await
            .unwrap();
        let request = store
            .requests()
            .request_by_id(REQUEST_ID)
            .await
            .unwrap()
            .unwrap();
        let pack = request_pack(revision);
        persist_pack(&store, "scheduler/repo", &pack, false).await;
        let tx = store.db.begin().await.unwrap();
        crate::db::git_segments::register_request_pool_pack(&tx, &request, &pack, 20)
            .await
            .unwrap()
            .commit(tx, 20)
            .await
            .unwrap();
        let job = entities::git_compaction_job::Entity::find_by_id("scheduler/repo")
            .one(store.db.as_ref())
            .await
            .unwrap();
        assert_eq!(job.is_some(), revision > 8, "after revision {revision}");
    }
}
