use super::*;
use crate::db::locks::{RepositoryLock, lock_repository, wait_for_aggregate_waiter};
use sea_orm::{DatabaseTransaction, TransactionTrait};
use std::time::Duration;

async fn holding_main(store: &MetadataStore) -> DatabaseTransaction {
    let held = store.db.begin().await.unwrap();
    lock_repository(&held, "owner/repo", RepositoryLock::MainWrite)
        .await
        .unwrap();
    held
}

async fn without_waiting<T>(work: impl Future<Output = T>, what: &str) -> T {
    tokio::time::timeout(Duration::from_secs(10), work)
        .await
        .unwrap_or_else(|_| panic!("{what} must not wait for a main write"))
}

#[tokio::test]
async fn request_discussions_replies_and_revisions_commit_while_main_is_written() {
    let store = postgres_store();
    start_public_request(&store).await;
    let main = holding_main(&store).await;

    without_waiting(
        crate::db::test_support::request_fixtures::discussion_created(
            &store.requests(),
            scope_domain::requests::CreateRequestDiscussionInput {
                request_id: "req_1".into(),
                id: "discussion_during_main".into(),
                actor_user_id: "user_public".into(),
                client_discussion_id: "client_during_main".into(),
                body_markdown: "Discussed during a main write".into(),
                anchor: None,
                now_unix: 4,
            },
        ),
        "a discussion",
    )
    .await;
    without_waiting(
        create_test_reply(
            &store,
            "discussion_during_main",
            "reply_during_main",
            None,
            5,
        ),
        "a reply",
    )
    .await;
    let revised = without_waiting(
        store
            .requests()
            .record_request_revision(RecordRequestRevisionInput {
                new_base: None,
                new_base_stack_depth: None,
                request_id: "req_1".into(),
                actor_user_id: "user_public".into(),
                expected_old_head_oid: Some("head".into()),
                new_head_oid: "head_during_main".into(),
                git_facts: RequestRevisionGitFacts {
                    contains_old_head: true,
                    contained_main_oid: None,
                    contained_main_descends_from_base: false,
                },
                event_id: "revision_during_main".into(),
                body: None,
                now_unix: 6,
            }),
        "a request revision",
    )
    .await
    .unwrap();

    assert_eq!(
        revised.request.change().unwrap().head_oid,
        "head_during_main"
    );
    main.rollback().await.unwrap();
}

#[tokio::test]
async fn repository_deletion_waits_for_main_and_request_work_in_flight() {
    let store = postgres_store();
    start_public_request(&store).await;
    let incarnation = store
        .repositories()
        .repository_for_tests("owner/repo")
        .await
        .unwrap()
        .unwrap()
        .incarnation();
    let main = holding_main(&store).await;
    let request_work = store.db.begin().await.unwrap();
    super::super::super::request_access::lock_request_repository(
        &request_work,
        "req_1",
        "user_public",
    )
    .await
    .unwrap();

    let deleting_store = store.clone();
    let deleting = tokio::spawn(async move {
        deleting_store
            .repositories()
            .delete_repo("owner", "repo", &incarnation, "user_owner", 10)
            .await
    });
    wait_for_aggregate_waiter(&store, "repository", "owner/repo").await;
    request_work.commit().await.unwrap();
    assert!(
        !deleting.is_finished(),
        "deletion bypassed a main write that was still in flight"
    );
    main.commit().await.unwrap();

    tokio::time::timeout(Duration::from_secs(60), deleting)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(
        store
            .repositories()
            .repository_for_tests("owner/repo")
            .await
            .unwrap()
            .is_none()
    );
}
