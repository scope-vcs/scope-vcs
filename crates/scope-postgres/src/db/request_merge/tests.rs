mod file_rules;
mod landed;
mod merge_turn_fence;
mod projection_folds;
mod push_paths;

use crate::db::{
    AuthorizeRequestAutoMergeCommand, CancelRequestAutoMergeCommand,
    ClaimDueRequestAutoMergesCommand, ExpectedRequestAutoMerge, MergeRequestContentCommand,
    MetadataStore, RecordRequestChecksCommand, RepositoryMergeTurn,
    requests::tests::{
        postgres_store, start_public_request,
        terminal_effects::{assert_terminal_effects, seed_terminal_effects},
    },
};
use scope_domain::{
    content::{DEFAULT_GIT_FILE_MODE, SourceBlob},
    content_ref::ContentRef,
    landing_file::RepositoryLandingFileMutation,
    policy::ScopePath,
    repository::{
        git::{GitHead, GitPoolPack, GitPoolPackOwner, GitPoolPackStorage},
        updates::RequestMergeOrigin,
    },
    requests::{
        GITHUB_CHECK_MERGE_FRESHNESS_SECS, RecordRequestRevisionInput, RequestCheckEvaluation,
        RequestCloseReason, RequestRevisionGitFacts, RequestState,
    },
    reviewed_updates::content::{
        ReviewedContentChange, ReviewedUpdateInput, apply_reviewed_update_to_repo,
    },
};

const BASE_HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REQUEST_HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const CHECK_HEAD: &str = "dddddddddddddddddddddddddddddddddddddddd";
const MERGED_HEAD: &str = "cccccccccccccccccccccccccccccccccccccccc";
const GITHUB_READ_AT: u64 = 5;

async fn merge_turn(store: &MetadataStore) -> RepositoryMergeTurn {
    store
        .repositories()
        .acquire_merge_turn("owner/repo")
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn locked_merge_derives_maintainer_authorization_before_content_persistence() {
    let store = merge_store().await;
    let prepared = merge_preparation(&store).await;

    let error = store
        .requests()
        .merge_request_content(
            &merge_turn(&store).await,
            merge_command(&store, "user_public", prepared).await,
        )
        .await
        .unwrap_err();

    assert_eq!(
        error.kind,
        crate::error::PostgresErrorKind::PermissionDenied
    );
    assert_eq!(error.message, "repo maintainer required");
    let repo = store
        .repositories()
        .repository_for_tests("owner/repo")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(repo.git_head.unwrap().head_oid, BASE_HEAD);
    assert_eq!(
        store
            .requests()
            .request_for_tests("req_1")
            .await
            .unwrap()
            .unwrap()
            .state(),
        RequestState::Open
    );
}

#[tokio::test]
async fn locked_merge_allows_owner_and_persists_content_and_request_once() {
    let store = merge_store().await;
    let prepared = merge_preparation(&store).await;
    seed_terminal_effects(&store).await;
    resolved_asks(&store).await;

    let mutation = store
        .requests()
        .merge_request_content(
            &merge_turn(&store).await,
            merge_command(&store, "user_owner", prepared).await,
        )
        .await
        .unwrap();

    assert_eq!(mutation.request.request.state(), RequestState::Merged);
    assert_eq!(mutation.git_head.head_oid, MERGED_HEAD);
    let repo = store
        .repositories()
        .repository_for_tests("owner/repo")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(repo.git_head.unwrap().head_oid, MERGED_HEAD);
    assert_eq!(repo.graph.commits.len(), 2);
    assert_terminal_effects(&store, "event_merged_user_owner").await;
    let fulfilled = store
        .requests()
        .request_by_id("req_resolved")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fulfilled.state(), RequestState::Closed);
    assert_eq!(
        fulfilled.close_reason(),
        Some(RequestCloseReason::Completed)
    );
    assert_eq!(fulfilled.close_named_request_id(), Some("req_1"));
    assert_eq!(fulfilled.closed_by_user_id(), Some("user_owner"));
    let worked = store
        .requests()
        .request_by_id("req_worked")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(worked.state(), RequestState::Asked);
}

async fn resolved_asks(store: &super::super::MetadataStore) {
    for (id, issue) in [("req_resolved", 401), ("req_worked", 402)] {
        store
            .requests()
            .open_request_from_ask(crate::db::OpenRequestFromAskCommand {
                input: scope_domain::requests::OpenRequestFromAskInput {
                    id: id.to_string(),
                    repo_id: "owner/repo".to_string(),
                    title: format!("Ask {issue}"),
                    ask: scope_domain::requests::RequestAsk {
                        number: 0,
                        origin: scope_domain::requests::RequestAskOrigin::GitHubIssue {
                            github_account_id: 7,
                            github_issue_number: issue,
                            source_url: format!("https://github.com/owner/repo/issues/{issue}"),
                        },
                        text_markdown: String::new(),
                        asked_at_unix: 1,
                    },
                    view: scope_domain::views::ViewId::parse("public").unwrap(),
                    event_id: format!("event_{id}"),
                    now_unix: 2,
                },
                asker: scope_domain::github::account::GitHubAccount::new(
                    7,
                    "tomasz-k",
                    scope_domain::github::account::GitHubAccountType::User,
                    None,
                )
                .unwrap(),
            })
            .await
            .unwrap();
    }
    store
        .admin()
        .execute_for_tests(
            "INSERT INTO scope_request_links (resolving_request_id, resolved_request_id, created_at_unix)
                VALUES ('req_1', 'req_resolved', 2), ('req_1', 'req_worked', 2);
             UPDATE scope_requests
                SET name = 'worked-ask', head_oid = repeat('a', 40),
                    main_ancestor_oid = repeat('a', 40), review_base_oid = repeat('a', 40),
                    base_kind = 'Main', base_version = 1, stack_status = 'main',
                    stack_depth = 1, author_user_id = 'user_owner', author_role = 'Owner'
              WHERE id = 'req_worked'",
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn a_native_merge_by_a_member_without_push_access_lands_a_waiting_github_merge() {
    use crate::db::github::pull_requests::tests::{
        claim,
        merge_landing::{finish_merged, squash_merged_on_github},
        oid, push_succeeds, submitted_full_view_request,
    };
    let store = merge_store_with_github(true).await;
    apply_github_result(&store, true).await;
    store
        .repositories()
        .set_github_review_bot_pull_requests("owner/repo", "user_owner", true, 1)
        .await
        .unwrap();
    let mut waiting = submitted_full_view_request(&store, "req_waiting").await;
    waiting.change_mut().unwrap().head_oid = oid('e');
    crate::db::request_rows::save_request_row(store.db.as_ref(), &waiting)
        .await
        .unwrap();
    push_succeeds(&store, "req_waiting", 'e', 4).await;
    let merged = squash_merged_on_github(claim(&store, "claim_1", 4).await.remove(0), &oid('e'));
    store
        .requests()
        .finish_github_pull_request(
            &merged,
            "claim_1",
            crate::db::GitHubJobOutcome::Succeeded(()),
            None,
            4,
        )
        .await
        .unwrap();
    assert!(claim(&store, "claim_2", 5).await.is_empty());
    member_without_push_access(&store).await;
    let prepared = merge_preparation(&store).await;

    store
        .requests()
        .merge_request_content(
            &merge_turn(&store).await,
            merge_command(&store, "user_guest", prepared).await,
        )
        .await
        .unwrap();
    let tx = sea_orm::TransactionTrait::begin(store.db.as_ref())
        .await
        .unwrap();
    let advance = super::latest_main_advance(&tx, "owner/repo")
        .await
        .unwrap()
        .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(advance.advanced_by_user_id.as_deref(), Some("user_guest"));
    assert_eq!(
        advance.kind,
        scope_domain::requests::MainAdvanceKind::NativeMerge
    );

    let requeued = claim(&store, "claim_3", 5).await.remove(0);
    assert_eq!(requeued.request_id, "req_waiting");
    assert_eq!(
        finish_merged(&store, &requeued, "claim_3", 'c')
            .await
            .unwrap(),
        crate::db::GitHubPullRequestFinish::RecordedAndLanded {
            stopped_auto_merges: Vec::new(),
        }
    );
    let landed = store
        .requests()
        .request_for_tests("req_waiting")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(landed.state(), RequestState::Merged);
    assert_eq!(landed.merged_by_user_id(), Some("user_guest"));
}

#[tokio::test]
async fn cancellation_after_preparation_fences_the_final_content_commit() {
    let store = merge_store().await;
    store
        .requests()
        .authorize_request_auto_merge(AuthorizeRequestAutoMergeCommand {
            request_id: "req_1".into(),
            actor_user_id: "user_owner".into(),
            expected_revision_id: "event_merge_revision".into(),
            expected_head_oid: REQUEST_HEAD.into(),
            intent_id: "intent_cancel_race".into(),
            event_id: "event_auto_merge_enabled".into(),
            now_unix: 7,
        })
        .await
        .unwrap();
    let claim = store
        .requests()
        .claim_due_request_auto_merges(ClaimDueRequestAutoMergesCommand {
            now_unix: 7,
            lease_expires_at_unix: 100,
            limit: 1,
        })
        .await
        .unwrap()
        .pop()
        .unwrap();
    let prepared = merge_preparation(&store).await;
    store
        .requests()
        .cancel_request_auto_merge(CancelRequestAutoMergeCommand {
            request_id: "req_1".into(),
            actor_user_id: "user_owner".into(),
            expected_intent_id: claim.intent.id.clone(),
            event_id: "event_auto_merge_cancelled".into(),
            now_unix: 8,
        })
        .await
        .unwrap();

    let mut command = merge_command(&store, "user_owner", prepared).await;
    command.now_unix = 9;
    command.expected_auto_merge = Some(ExpectedRequestAutoMerge {
        intent_id: claim.intent.id,
        revision_id: claim.intent.revision_id,
        head_oid: claim.intent.head_oid,
        claim_token: claim.claim_token,
        fulfilled_event_id: "event_auto_merge_fulfilled".into(),
    });
    let error = store
        .requests()
        .merge_request_content(&merge_turn(&store).await, command)
        .await
        .unwrap_err();
    assert_eq!(error.kind, crate::error::PostgresErrorKind::Conflict);
    assert_eq!(error.message, "auto-merge claim is no longer current");
    let repo = store
        .repositories()
        .repository_for_tests("owner/repo")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(repo.git_head.unwrap().head_oid, BASE_HEAD);
    assert_eq!(repo.graph.commits.len(), 1);
    assert_eq!(
        store
            .requests()
            .request_for_tests("req_1")
            .await
            .unwrap()
            .unwrap()
            .state(),
        RequestState::Open
    );
}

#[tokio::test]
async fn stale_manual_preparation_does_not_stop_a_current_auto_merge_intent() {
    let store = merge_store().await;
    store
        .requests()
        .authorize_request_auto_merge(AuthorizeRequestAutoMergeCommand {
            request_id: "req_1".into(),
            actor_user_id: "user_owner".into(),
            expected_revision_id: "event_merge_revision".into(),
            expected_head_oid: REQUEST_HEAD.into(),
            intent_id: "intent_after_manual_prepare".into(),
            event_id: "event_auto_merge_enabled_after_manual_prepare".into(),
            now_unix: 7,
        })
        .await
        .unwrap();
    let prepared = merge_preparation(&store).await;
    let mut stale_manual = merge_command(&store, "user_owner", prepared).await;
    stale_manual.expected_request_head_oid = BASE_HEAD.into();
    stale_manual.now_unix = 8;

    let error = store
        .requests()
        .merge_request_content(&merge_turn(&store).await, stale_manual)
        .await
        .unwrap_err();
    assert_eq!(error.kind, crate::error::PostgresErrorKind::Conflict);
    assert_eq!(
        store
            .requests()
            .request_auto_merge_intent("req_1")
            .await
            .unwrap()
            .unwrap()
            .status,
        scope_domain::requests::RequestAutoMergeIntentStatus::Active
    );
    let repo = store
        .repositories()
        .repository_for_tests("owner/repo")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(repo.git_head.unwrap().head_oid, BASE_HEAD);
    assert_eq!(repo.graph.commits.len(), 1);
}

#[derive(Clone)]
struct MergePreparation {
    expected_git_frontier: scope_domain::repository::git::GitFrontier,
    expected_repo_change_version: u64,
    update: ReviewedUpdateInput,
}

async fn member_without_push_access(store: &super::super::MetadataStore) {
    use scope_domain::repository::collaboration::{RepositoryMember, RepositoryMemberPermissions};
    let mut repo = store
        .repositories()
        .repository_for_tests("owner/repo")
        .await
        .unwrap()
        .unwrap();
    repo.collaboration.members.push(RepositoryMember {
        repo_id: repo.record.id.clone(),
        user_id: "user_guest".into(),
        permissions: RepositoryMemberPermissions {
            can_push: false,
            can_change_file_visibility: false,
            view: scope_domain::views::ViewId::parse("private").unwrap(),
        },
        created_at_unix: 1,
        updated_at_unix: 1,
    });
    store
        .repositories()
        .replace_repository_for_tests(repo)
        .await
        .unwrap();
}

async fn merge_store() -> super::super::MetadataStore {
    merge_store_with_github(false).await
}

async fn merge_store_with_github(github: bool) -> super::super::MetadataStore {
    let store = postgres_store();
    let mut repo = store
        .repositories()
        .repository_for_tests("owner/repo")
        .await
        .unwrap()
        .unwrap();
    let initial_update = reviewed_update(
        &repo,
        BASE_HEAD,
        1,
        None,
        "/.scope/RULES.md",
        source_blob("rules-content"),
    );
    apply_reviewed_update_to_repo(&mut repo, initial_update).unwrap();
    store
        .repositories()
        .replace_repository_for_tests(repo)
        .await
        .unwrap();
    start_public_request(&store).await;
    let public_main = super::super::projection_read_models::live_projection_read_model(
        store.db.as_ref(),
        "owner/repo",
        2,
        &scope_domain::views::ViewId::parse("public").unwrap(),
    )
    .await
    .unwrap()
    .unwrap()
    .head_oid
    .unwrap();
    store
        .requests()
        .mutate_request_for_tests("req_1", |request| {
            let change = request.change.as_mut().unwrap();
            change.base = scope_domain::requests::RequestBase::Main {
                review_base_oid: public_main.clone(),
            };
            change.main_ancestor_oid = public_main;
            request.lifecycle = scope_domain::requests::RequestLifecycle {
                submitted_at_unix: Some(4),
                ..request.lifecycle.clone()
            };
            request.updated_at_unix = 4;
        })
        .await
        .unwrap();
    store
        .requests()
        .record_request_revision(RecordRequestRevisionInput {
            new_base: None,
            new_base_stack_depth: None,
            request_id: "req_1".into(),
            actor_user_id: "user_public".into(),
            expected_old_head_oid: Some("head".into()),
            new_head_oid: REQUEST_HEAD.into(),
            git_facts: RequestRevisionGitFacts {
                contains_old_head: true,
                contained_main_oid: None,
                contained_main_descends_from_base: false,
            },
            event_id: "event_merge_revision".into(),
            body: None,
            now_unix: 5,
        })
        .await
        .unwrap();
    let request = store
        .requests()
        .request_for_tests("req_1")
        .await
        .unwrap()
        .unwrap();
    let revision = super::super::request_revision_rows::latest_revision_for_request(
        store.db.as_ref(),
        "req_1",
    )
    .await
    .unwrap()
    .unwrap();
    let context =
        scope_domain::requests::RequestCheckContext::for_revision(&request, &revision).unwrap();
    let evaluation = if github {
        use sea_orm::ConnectionTrait;
        store.db.execute_unprepared("INSERT INTO scope_github_connections (repo_id, installation_id, github_repository_id, github_full_name, connected_by_user_id, connected_at_unix, status) VALUES ('owner/repo', 7, 42, 'octo/repo', 'user_owner', 1, 'Connected')").await.unwrap();
        github_evaluation(
            &request,
            &context,
            scope_domain::requests::GitHubTestedCommit::CheckCommit {
                oid: CHECK_HEAD.into(),
                base: scope_domain::requests::CheckCommitBase::new(BASE_HEAD, BASE_HEAD).unwrap(),
            },
        )
    } else {
        RequestCheckEvaluation::no_checks(&context, 5).unwrap()
    };
    store
        .requests()
        .record_request_checks(RecordRequestChecksCommand {
            repository_incarnation: store
                .repositories()
                .repository_record("owner/repo")
                .await
                .unwrap()
                .unwrap()
                .incarnation(),
            expected_canonical_main_oid: store
                .requests()
                .request_check_base("owner/repo")
                .await
                .unwrap(),
            evaluation,
            push_to_github: false,
        })
        .await
        .unwrap();
    store
}

async fn merge_preparation(store: &super::super::MetadataStore) -> MergePreparation {
    let repo = store
        .repositories()
        .repository_for_tests("owner/repo")
        .await
        .unwrap()
        .unwrap();
    let update = reviewed_update(
        &repo,
        MERGED_HEAD,
        2,
        Some(BASE_HEAD),
        "/README.md",
        source_blob("merged-content"),
    );
    MergePreparation {
        expected_git_frontier: repo.git_head.as_ref().unwrap().frontier(),
        expected_repo_change_version: repo.record.change_version,
        update,
    }
}

fn reviewed_update(
    repo: &scope_domain::repository::Repository,
    head_oid: &str,
    sequence: u64,
    base_oid: Option<&str>,
    path: &str,
    content: SourceBlob,
) -> ReviewedUpdateInput {
    ReviewedUpdateInput {
        occurred_at_unix: None,
        branch: "refs/heads/main".to_string(),
        author_id: "user_owner".to_string(),
        message: format!("update {head_oid}"),
        git_head: GitHead::new(
            head_oid.to_string(),
            sequence,
            repo.record.change_version + 1,
        ),
        main_pack: GitPoolPack {
            id: format!("main-pack-{head_oid}"),
            owner: GitPoolPackOwner::Main {
                first_sequence: sequence,
                last_sequence: sequence,
            },
            head_oid: head_oid.to_string(),
            prerequisites: base_oid.map(str::to_string).into_iter().collect(),
            storage: GitPoolPackStorage::Inline {
                sealed: head_oid.as_bytes().to_vec(),
            },
        },
        changes: vec![ReviewedContentChange {
            path: ScopePath::parse(path).unwrap(),
            content: Some(content),
        }],
        previous_config: Some(repo.repo_config.clone()),
        config: repo.repo_config.clone(),
        open_requests_by_view: Default::default(),
    }
}

fn source_blob(label: &str) -> SourceBlob {
    SourceBlob {
        content_ref: ContentRef::git_bundle_sha256(format!("sha256-{label}")),
        sha256: format!("sha256-{label}"),
        git_oid: scope_domain::content_ref::git_blob_oid(label.as_bytes()),
        git_file_mode: DEFAULT_GIT_FILE_MODE.to_string(),
        size_bytes: 1,
    }
}

async fn merge_command(
    store: &super::super::MetadataStore,
    actor_user_id: &str,
    prepared: MergePreparation,
) -> MergeRequestContentCommand {
    MergeRequestContentCommand {
        stack_children: Vec::new(),
        owner: "owner".to_string(),
        name: "repo".to_string(),
        request_id: "req_1".to_string(),
        actor_user_id: actor_user_id.to_string(),
        merged_event_id: format!("event_merged_{actor_user_id}"),
        expected_git_frontier: prepared.expected_git_frontier,
        expected_repo_change_version: prepared.expected_repo_change_version,
        expected_request_head_oid: REQUEST_HEAD.to_string(),
        expected_auto_merge: None,
        expected_merge_evidence: {
            let request = store
                .requests()
                .request_for_tests("req_1")
                .await
                .unwrap()
                .unwrap();
            store
                .requests()
                .request_merge_evidence(
                    &request.id,
                    &request.change().unwrap().head_oid,
                    request.change().unwrap().base_version,
                    request.change().unwrap().base.review_base_oid(),
                )
                .await
                .unwrap()
        },
        update: prepared.update,
        landing_file_mutation: RepositoryLandingFileMutation::Unchanged,
        origin: RequestMergeOrigin::Canonical {
            request_id: "req_1".to_string(),
            request_head_oid: REQUEST_HEAD.to_string(),
        },
        now_unix: 5,
    }
}

fn github_evaluation(
    request: &scope_domain::requests::Request,
    context: &scope_domain::requests::RequestCheckContext,
    tested: scope_domain::requests::GitHubTestedCommit,
) -> RequestCheckEvaluation {
    let names = vec!["test".to_string()];
    let mut evaluation = scope_domain::requests::RequestCheckPlan::evaluate_github(
        request,
        context,
        &scope_domain::views::Views::builtin(),
        scope_domain::requests::GitHubRequestChecks {
            github_repository_id: 42,
            tested,
            required_check_names: &names,
        },
        None,
        5,
    )
    .unwrap()
    .evaluation;
    evaluation.approve(5).unwrap();
    evaluation
}

fn github_commit() -> crate::db::GitHubCheckCommit {
    github_check_commit(CHECK_HEAD)
}

fn github_check_commit(check_oid: &str) -> crate::db::GitHubCheckCommit {
    crate::db::GitHubCheckCommit {
        repo_id: "owner/repo".into(),
        github_repository_id: 42,
        commit_oid: check_oid.into(),
    }
}

async fn apply_github_result(store: &super::super::MetadataStore, passed: bool) {
    apply_github_read(store, CHECK_HEAD, GITHUB_READ_AT, 0, passed).await;
}

async fn apply_github_read(
    store: &super::super::MetadataStore,
    check_oid: &str,
    read_at: u64,
    run_ids_after: u64,
    passed: bool,
) {
    use scope_domain::requests::{GitHubCheckConclusion, GitHubCheckRun, GitHubCheckStatus};
    let commit = github_check_commit(check_oid);
    let read = store
        .requests()
        .start_github_check_read(&commit)
        .await
        .unwrap();
    store
        .requests()
        .apply_github_check_read(
            &commit,
            read,
            read_at,
            &[GitHubCheckRun {
                commit_oid: check_oid.into(),
                name: "test".into(),
                github_check_run_id: run_ids_after + read,
                status: GitHubCheckStatus::Completed,
                conclusion: Some(if passed {
                    GitHubCheckConclusion::Success
                } else {
                    GitHubCheckConclusion::Failure
                }),
                details_url: None,
                check_suite_id: None,
            }],
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn manual_merge_rejects_check_reads_that_changed_after_preparation() {
    use crate::error::PostgresErrorKind::{Conflict, Unavailable};
    for (change, kind) in [
        ("in-flight", Unavailable),
        ("failed", Conflict),
        ("new-passing-read", Conflict),
        ("expired", Unavailable),
    ] {
        let store = merge_store_with_github(true).await;
        apply_github_result(&store, true).await;
        let prepared = merge_preparation(&store).await;
        let mut command = merge_command(&store, "user_owner", prepared).await;
        match change {
            "in-flight" => {
                store
                    .requests()
                    .start_github_check_read(&github_commit())
                    .await
                    .unwrap();
            }
            "failed" => apply_github_result(&store, false).await,
            "new-passing-read" => apply_github_result(&store, true).await,
            "expired" => command.now_unix = 65,
            _ => unreachable!(),
        }
        let error = store
            .requests()
            .merge_request_content(&merge_turn(&store).await, command)
            .await
            .unwrap_err();
        assert_eq!(error.kind, kind, "{change}");
        let repo = store
            .repositories()
            .repository_for_tests("owner/repo")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(repo.git_head.unwrap().head_oid, BASE_HEAD, "{change}");
        assert_eq!(
            store
                .requests()
                .request_for_tests("req_1")
                .await
                .unwrap()
                .unwrap()
                .state(),
            RequestState::Open,
            "{change}"
        );
    }
}

#[tokio::test]
async fn final_merge_fences_check_reads_and_rejects_expiry_while_publication_waits() {
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};
    for expires in [false, true] {
        let store = merge_store_with_github(true).await;
        apply_github_result(&store, true).await;
        let prepared = merge_preparation(&store).await;
        let mut command = merge_command(&store, "user_owner", prepared).await;
        if expires {
            command.now_unix = GITHUB_READ_AT + GITHUB_CHECK_MERGE_FRESHNESS_SECS - 3;
        }
        let turn = merge_turn(&store).await;
        let held = store.db.begin().await.unwrap();
        let holder_pid: i32 = held
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Postgres,
                "SELECT pg_backend_pid() AS pid",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "pid")
            .unwrap();
        held.execute_unprepared(
            "SELECT id FROM scope_repositories WHERE id = 'owner/repo' FOR UPDATE",
        )
        .await
        .unwrap();
        let merge_store = store.clone();
        let merge = tokio::spawn(async move {
            merge_store
                .requests()
                .merge_request_content(&turn, command)
                .await
        });
        let merge_pid = super::super::locks::wait_for_transaction_waiter(&store, holder_pid).await;
        let read_store = store.clone();
        let read = tokio::spawn(async move {
            read_store
                .requests()
                .start_github_check_read(&github_commit())
                .await
        });
        super::super::locks::wait_for_transaction_waiter(&store, merge_pid).await;
        assert!(!read.is_finished());
        if expires {
            tokio::time::pause();
            tokio::time::advance(std::time::Duration::from_secs(4)).await;
        }
        held.commit().await.unwrap();
        let result = merge.await.unwrap();
        if expires {
            tokio::time::resume();
        }
        if expires {
            assert_eq!(
                result.unwrap_err().kind,
                crate::error::PostgresErrorKind::Unavailable
            );
        } else {
            assert_eq!(
                result.unwrap().request.request.state(),
                RequestState::Merged
            );
        }
        assert_eq!(read.await.unwrap().unwrap(), 2);
        assert_eq!(
            store
                .requests()
                .request_for_tests("req_1")
                .await
                .unwrap()
                .unwrap()
                .state(),
            if expires {
                RequestState::Open
            } else {
                RequestState::Merged
            }
        );
        assert_eq!(
            store
                .repositories()
                .repository_for_tests("owner/repo")
                .await
                .unwrap()
                .unwrap()
                .git_head
                .unwrap()
                .head_oid,
            if expires { BASE_HEAD } else { MERGED_HEAD }
        );
    }
}

#[tokio::test]
async fn a_batched_merge_whose_checks_expire_before_the_batch_commits_does_not_land() {
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};
    let store = merge_store_with_github(true).await;
    apply_github_result(&store, true).await;
    let prepared = merge_preparation(&store).await;
    let mut fresh = merge_command(&store, "user_owner", prepared).await;
    fresh.now_unix = GITHUB_READ_AT + GITHUB_CHECK_MERGE_FRESHNESS_SECS - 3;
    store
        .requests()
        .start_request(scope_domain::requests::StartRequestInput {
            id: "req_2".to_string(),
            name: "slow-neighbor".to_string(),
            event_id: "event_started_req_2".to_string(),
            ..crate::db::requests::tests::public_start_input()
        })
        .await
        .unwrap();
    let mut neighbor = fresh.clone();
    neighbor.request_id = "req_2".to_string();
    neighbor.merged_event_id = "event_merged_req_2".to_string();

    let turn = merge_turn(&store).await;
    let held = store.db.begin().await.unwrap();
    let holder_pid: i32 = held
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "pid")
        .unwrap();
    super::super::acquire_aggregate_lock(&held, "request", "req_2")
        .await
        .unwrap();
    let merge_store = store.clone();
    let batch = tokio::spawn(async move {
        merge_store
            .requests()
            .merge_request_contents(&turn, vec![fresh, neighbor])
            .await
    });
    super::super::locks::wait_for_transaction_waiter(&store, holder_pid).await;
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(4)).await;
    held.commit().await.unwrap();

    let outcome = batch.await.unwrap().unwrap();
    tokio::time::resume();
    assert!(outcome.landed.is_empty());
    assert_eq!(
        outcome.rejected.unwrap().kind,
        crate::error::PostgresErrorKind::Unavailable
    );
    assert_eq!(
        store
            .requests()
            .request_for_tests("req_1")
            .await
            .unwrap()
            .unwrap()
            .state(),
        RequestState::Open
    );
    assert_eq!(
        store
            .repositories()
            .repository_for_tests("owner/repo")
            .await
            .unwrap()
            .unwrap()
            .git_head
            .unwrap()
            .head_oid,
        BASE_HEAD
    );
}
