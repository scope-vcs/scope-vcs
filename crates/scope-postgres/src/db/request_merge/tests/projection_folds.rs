use super::*;
use crate::db::{MetadataStore, entities, requests::tests::postgres_store};
use scope_domain::{
    repository::Repository,
    requests::{RecordWorkingRequestUploadInput, RequestActorRole, RequestBase, StartRequestInput},
    reviewed_updates::content::apply_request_merge_to_repo,
    views::ViewId,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, EntityTrait, Statement, TransactionTrait};
use std::collections::BTreeMap;

const SEEDED_FILES: usize = 240;

fn seeded_path(index: usize) -> String {
    format!(
        "/src/area-{}/module-{}/file-{index}.rs",
        index % 4,
        index % 12
    )
}

async fn seeded_store() -> (MetadataStore, Repository) {
    let store = postgres_store();
    let mut repo = store
        .repositories()
        .repository_for_tests("owner/repo")
        .await
        .unwrap()
        .unwrap();
    let mut seed = reviewed_update(
        &repo,
        BASE_HEAD,
        1,
        None,
        "/.scope/RULES.md",
        source_blob("rules-content"),
    );
    seed.changes
        .extend((0..SEEDED_FILES).map(|index| ReviewedContentChange {
            path: ScopePath::parse(seeded_path(index)).unwrap(),
            content: Some(source_blob(&format!("seed-{index}"))),
        }));
    apply_reviewed_update_to_repo(&mut repo, seed).unwrap();
    store
        .repositories()
        .replace_repository_for_tests(repo.clone())
        .await
        .unwrap();
    (store, repo)
}

async fn rows_read<C: ConnectionTrait>(conn: &C) -> BTreeMap<String, i64> {
    conn.query_all_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT relname::text AS name, coalesce(seq_tup_read, 0) + coalesce(idx_tup_fetch, 0) AS rows \
         FROM pg_stat_xact_user_tables WHERE relname LIKE 'scope_%'",
    ))
    .await
    .unwrap()
    .into_iter()
    .map(|row| {
        (
            row.try_get("", "name").unwrap(),
            row.try_get("", "rows").unwrap(),
        )
    })
    .collect()
}

#[tokio::test]
async fn a_main_push_reads_only_the_projection_rows_along_its_paths() {
    let (store, repo) = seeded_store().await;
    let tx = store.db.begin().await.unwrap();
    tx.execute_unprepared("SET LOCAL enable_seqscan = off")
        .await
        .unwrap();
    let repo_row = entities::repository::Entity::find_by_id("owner/repo")
        .one(&tx)
        .await
        .unwrap()
        .unwrap();
    let update = reviewed_update(
        &repo,
        MERGED_HEAD,
        2,
        Some(BASE_HEAD),
        &seeded_path(7),
        source_blob("pushed"),
    );
    crate::db::content_push_transactions::accept_and_persist_content_push(
        &tx,
        repo_row,
        update,
        RepositoryLandingFileMutation::Unchanged,
        6,
    )
    .await
    .unwrap()
    .unwrap();

    let read = rows_read(&tx).await;
    tx.rollback().await.unwrap();
    let loaded_and_rewritten = 2;
    let ancestors_per_view = 4;
    let views = 2;
    assert_eq!(
        read["scope_projection_files"], loaded_and_rewritten,
        "{read:?}"
    );
    assert!(
        read["scope_projection_trees"] <= loaded_and_rewritten * ancestors_per_view * views,
        "{read:?}"
    );
    assert!(
        read.get("scope_file_changes").copied().unwrap_or(0) <= 1,
        "{read:?}"
    );
}

async fn ready_request(store: &MetadataStore, id: &str, view: ViewId, head: &str, main: &str) {
    ready_request_checked_by(store, id, view, head, main, false).await;
}

async fn ready_request_checked_by(
    store: &MetadataStore,
    id: &str,
    view: ViewId,
    head: &str,
    main: &str,
    github_checked: bool,
) {
    let (author, role) = if view == ViewId::parse("public").unwrap() {
        ("user_public", RequestActorRole::Public)
    } else {
        ("user_owner", RequestActorRole::Owner)
    };
    store
        .requests()
        .start_request(StartRequestInput {
            id: id.into(),
            repo_id: "owner/repo".into(),
            name: id.replace('_', "-"),
            author_user_id: author.into(),
            title: None,
            author_role: role,
            author_view: view.clone(),
            view,
            base: RequestBase::Main {
                review_base_oid: main.into(),
            },
            main_ancestor_oid: main.into(),
            event_id: format!("event_started_{id}"),
            now_unix: 2,
        })
        .await
        .unwrap();
    store
        .requests()
        .record_working_request_upload(RecordWorkingRequestUploadInput {
            request_id: id.into(),
            actor_user_id: author.into(),
            expected_old_head_oid: None,
            new_head_oid: "head".into(),
            now_unix: 3,
        })
        .await
        .unwrap();
    store
        .requests()
        .mutate_request_for_tests(id, |request| {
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
            request_id: id.into(),
            actor_user_id: author.into(),
            expected_old_head_oid: Some("head".into()),
            new_head_oid: head.into(),
            git_facts: RequestRevisionGitFacts {
                contains_old_head: true,
                contained_main_oid: None,
                contained_main_descends_from_base: false,
            },
            event_id: format!("event_revision_{id}"),
            body: None,
            now_unix: 5,
        })
        .await
        .unwrap();
    let request = store
        .requests()
        .request_for_tests(id)
        .await
        .unwrap()
        .unwrap();
    let revision =
        crate::db::request_revision_rows::latest_revision_for_request(store.db.as_ref(), id)
            .await
            .unwrap()
            .unwrap();
    let context =
        scope_domain::requests::RequestCheckContext::for_revision(&request, &revision).unwrap();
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
            evaluation: if github_checked {
                github_evaluation(
                    &request,
                    &context,
                    scope_domain::requests::GitHubTestedCommit::Head,
                )
            } else {
                RequestCheckEvaluation::no_checks(&context, 5).unwrap()
            },
            push_to_github: false,
        })
        .await
        .unwrap();
}

async fn batch(
    store: &MetadataStore,
    base: &Repository,
    requests: &[(&str, &str, String)],
) -> Vec<MergeRequestContentCommand> {
    let mut proposed = base.clone();
    let mut commands = Vec::new();
    for (index, (id, head, path)) in requests.iter().enumerate() {
        let merged = format!("{:040x}", index + 1);
        let update = reviewed_update(
            &proposed,
            &merged,
            proposed.git_head.as_ref().unwrap().push_sequence + 1,
            Some(&proposed.git_head.as_ref().unwrap().head_oid),
            path,
            source_blob(&format!("merged-{id}")),
        );
        let origin = RequestMergeOrigin::Canonical {
            request_id: id.to_string(),
            request_head_oid: head.to_string(),
        };
        let request = store
            .requests()
            .request_for_tests(id)
            .await
            .unwrap()
            .unwrap();
        let change = request.change().unwrap();
        commands.push(MergeRequestContentCommand {
            stack_children: Vec::new(),
            owner: "owner".into(),
            name: "repo".into(),
            request_id: id.to_string(),
            actor_user_id: "user_owner".into(),
            merged_event_id: format!("event_merged_{id}"),
            expected_git_frontier: proposed.git_head.as_ref().unwrap().frontier(),
            expected_repo_change_version: proposed.record.change_version,
            expected_request_head_oid: head.to_string(),
            expected_auto_merge: None,
            expected_merge_evidence: store
                .requests()
                .request_merge_evidence(
                    &request.id,
                    &change.head_oid,
                    change.base_version,
                    change.base.review_base_oid(),
                )
                .await
                .unwrap(),
            update: update.clone(),
            landing_file_mutation: RepositoryLandingFileMutation::Unchanged,
            origin: origin.clone(),
            now_unix: 5,
        });
        apply_request_merge_to_repo(&mut proposed, update, origin).unwrap();
    }
    commands
}

async fn log_read_model_writes(store: &MetadataStore) {
    store
        .db
        .execute_unprepared(
            "CREATE TABLE read_model_writes (audience text NOT NULL);
             CREATE FUNCTION log_read_model_write() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN INSERT INTO read_model_writes VALUES (NEW.audience); RETURN NULL; END $$;
             CREATE TRIGGER log_read_model_write AFTER INSERT OR UPDATE
                 ON scope_projection_read_models FOR EACH ROW
                 EXECUTE FUNCTION log_read_model_write();",
        )
        .await
        .unwrap();
}

async fn read_model_writes(store: &MetadataStore) -> Vec<(String, i64)> {
    store
        .db
        .query_all_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT audience, count(*) AS writes FROM read_model_writes GROUP BY 1 ORDER BY 1",
        ))
        .await
        .unwrap()
        .into_iter()
        .map(|row| {
            (
                row.try_get("", "audience").unwrap(),
                row.try_get("", "writes").unwrap(),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_merge_batch_folds_its_projections_once_without_reading_untouched_rows() {
    let (store, repo) = seeded_store().await;
    let main = repo.git_head.clone().unwrap().head_oid;
    let mut requests = Vec::new();
    for index in 0..4 {
        let id = format!("req_private_{index}");
        let head = format!("{:040x}", 0xb000 + index);
        ready_request(&store, &id, ViewId::parse("private").unwrap(), &head, &main).await;
        requests.push((id, head, seeded_path(index * 5)));
    }
    let requests = requests
        .iter()
        .map(|(id, head, path)| (id.as_str(), head.as_str(), path.clone()))
        .collect::<Vec<_>>();
    let commands = batch(&store, &repo, &requests).await;
    let untouched = "path NOT IN ('/src/area-0/module-0/file-0.rs', '/src/area-1/module-5/file-5.rs', \
                     '/src/area-2/module-10/file-10.rs', '/src/area-3/module-3/file-15.rs')";
    store
        .db
        .execute_unprepared(&format!(
            "UPDATE scope_projection_files SET object_key = 'unreadable' WHERE {untouched};
             UPDATE scope_projection_trees SET entries = '\\x00' WHERE path LIKE 'src/area-%/module-%' AND path NOT IN \
             ('src/area-0/module-0', 'src/area-1/module-5', 'src/area-2/module-10', 'src/area-3/module-3');"
        ))
        .await
        .unwrap();
    log_read_model_writes(&store).await;

    let outcome = store
        .requests()
        .merge_request_contents(&merge_turn(&store).await, commands)
        .await
        .unwrap();

    assert!(outcome.rejected.is_none(), "{:?}", outcome.rejected);
    assert_eq!(outcome.landed.len(), 4);
    assert_eq!(
        read_model_writes(&store).await,
        [("private".to_string(), 1), ("public".to_string(), 1)]
    );
    let unread = store
        .db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!(
                "SELECT (SELECT count(*) FROM scope_projection_files WHERE object_key = 'unreadable') AS files, \
                 (SELECT count(*) FROM scope_projection_trees WHERE entries = '\\x00') AS trees, \
                 (SELECT count(*) FROM scope_projection_files WHERE {untouched}) AS untouched"
            ),
        ))
        .await
        .unwrap()
        .unwrap();
    let files: i64 = unread.try_get("", "files").unwrap();
    assert_eq!(files, unread.try_get::<i64>("", "untouched").unwrap());
    assert_eq!(unread.try_get::<i64>("", "trees").unwrap(), 2 * 8);
}

#[tokio::test]
async fn a_later_merge_in_a_batch_sees_the_view_main_an_earlier_merge_moved() {
    let (store, repo) = seeded_store().await;
    let public_main = crate::db::projection_read_models::live_projection_read_model(
        store.db.as_ref(),
        "owner/repo",
        repo.record.content_version,
        &ViewId::parse("public").unwrap(),
    )
    .await
    .unwrap()
    .unwrap()
    .head_oid
    .unwrap();
    let heads = [format!("{:040x}", 0xc001), format!("{:040x}", 0xc002)];
    for (index, head) in heads.iter().enumerate() {
        ready_request(
            &store,
            &format!("req_public_{index}"),
            ViewId::parse("public").unwrap(),
            head,
            &public_main,
        )
        .await;
    }
    let commands = batch(
        &store,
        &repo,
        &[
            ("req_public_0", &heads[0], "/README.md".into()),
            ("req_public_1", &heads[1], "/CHANGELOG.md".into()),
        ],
    )
    .await;

    let outcome = store
        .requests()
        .merge_request_contents(&merge_turn(&store).await, commands)
        .await
        .unwrap();

    assert_eq!(outcome.landed.len(), 1);
    assert_eq!(
        outcome.rejected.unwrap().message,
        "Request view main moved. Run scope request restack, then scope request push."
    );
    assert_eq!(
        store
            .requests()
            .request_for_tests("req_public_1")
            .await
            .unwrap()
            .unwrap()
            .state(),
        RequestState::Open
    );
}

#[tokio::test]
async fn checks_that_expire_during_the_final_projection_fold_do_not_land() {
    use std::sync::atomic::{AtomicU64, Ordering};

    for expires in [false, true] {
        let store = merge_store_with_github(true).await;
        apply_github_read(&store, CHECK_HEAD, GITHUB_READ_AT + 15, 0, true).await;
        let repo = store
            .repositories()
            .repository_for_tests("owner/repo")
            .await
            .unwrap()
            .unwrap();
        let version = repo.record.content_version;
        let private_main = crate::db::projection_read_models::live_projection_read_model(
            store.db.as_ref(),
            "owner/repo",
            version,
            &ViewId::parse("private").unwrap(),
        )
        .await
        .unwrap()
        .unwrap()
        .head_oid
        .unwrap();
        let private_head = format!("{:040x}", 0xd001);
        ready_request_checked_by(
            &store,
            "req_private",
            ViewId::parse("private").unwrap(),
            &private_head,
            &private_main,
            true,
        )
        .await;
        apply_github_read(&store, &private_head, GITHUB_READ_AT, 1_000, true).await;
        let mut commands = batch(
            &store,
            &repo,
            &[
                ("req_1", REQUEST_HEAD, "/README.md".into()),
                ("req_private", &private_head, "/src/private.rs".into()),
            ],
        )
        .await;
        for command in &mut commands {
            command.now_unix = if expires {
                GITHUB_READ_AT + GITHUB_CHECK_MERGE_FRESHNESS_SECS - 3
            } else {
                GITHUB_READ_AT + 15
            };
        }
        let elapsed = AtomicU64::new(0);
        let outcome = store
            .requests()
            .merge_request_contents_with_clock(
                &merge_turn(&store).await,
                commands,
                || elapsed.load(Ordering::SeqCst),
                || {
                    elapsed.fetch_add(4, Ordering::SeqCst);
                },
            )
            .await
            .unwrap();

        let landed = outcome
            .landed
            .iter()
            .map(|mutation| mutation.request.request.id.as_str())
            .collect::<Vec<_>>();
        let current = store
            .repositories()
            .repository_for_tests("owner/repo")
            .await
            .unwrap()
            .unwrap();
        let state = |id: &'static str| {
            let store = store.clone();
            async move {
                store
                    .requests()
                    .request_for_tests(id)
                    .await
                    .unwrap()
                    .unwrap()
                    .state()
            }
        };
        if expires {
            assert_eq!(landed, ["req_1"]);
            assert_eq!(
                outcome.rejected.unwrap().message,
                "request CI confirmation expired; retry merge"
            );
            assert_eq!(state("req_private").await, RequestState::Open);
            assert_eq!(current.record.content_version, version + 1);
            assert_eq!(current.git_head.unwrap().head_oid, format!("{:040x}", 1));
        } else {
            assert_eq!(landed, ["req_1", "req_private"], "{:?}", outcome.rejected);
            assert_eq!(state("req_private").await, RequestState::Merged);
            assert_eq!(current.record.content_version, version + 2);
        }
        assert_eq!(state("req_1").await, RequestState::Merged);
        for view in [
            ViewId::parse("public").unwrap(),
            ViewId::parse("private").unwrap(),
        ] {
            assert!(
                crate::db::projection_read_models::live_projection_read_model(
                    store.db.as_ref(),
                    "owner/repo",
                    current.record.content_version,
                    &view,
                )
                .await
                .unwrap()
                .is_some(),
                "{expires} {view:?}"
            );
        }
    }
}
