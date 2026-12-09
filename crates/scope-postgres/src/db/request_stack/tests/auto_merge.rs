use super::*;
use crate::db::{AuthorizeRequestAutoMergeCommand, RecordRequestChecksCommand};
use scope_domain::requests::{RequestCheckContext, RequestCheckEvaluation};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

async fn root(store: &MetadataStore) -> Request {
    let request = start(
        store,
        "parent",
        RequestBase::Main {
            review_base_oid: "base".into(),
        },
        2,
    )
    .await;
    let main = "a".repeat(40);
    store.db.execute_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
        "INSERT INTO scope_git_heads (repo_id, head_oid, push_sequence, change_version, frontier_digest)
         VALUES ('owner/repo', $1, 1, 1, 'sha256-main-frontier')",
        [main.clone().into()])).await.unwrap();
    let mut publication = input(&request, &"b".repeat(40), "current_parent_revision", 5);
    publication.git_facts.contained_main_oid = Some(main);
    publication.git_facts.contained_main_descends_from_base = true;
    store
        .requests()
        .record_request_revision_with_stack(
            publication,
            request.change().unwrap().base_version,
            None,
            Vec::new(),
        )
        .await
        .unwrap()
        .request
}

#[tokio::test]
async fn failed_check_configuration_blocks_authorization_of_an_open_parent_dependency() {
    let store = crate::db::requests::tests::postgres_store();
    let parent = root(&store).await;
    let child = start(&store, "child", pin(&store, &parent).await, 7).await;
    let revision = store
        .requests()
        .latest_request_revision(&child.id)
        .await
        .unwrap()
        .unwrap();
    let context = RequestCheckContext::for_revision(&child, &revision).unwrap();
    store
        .requests()
        .record_request_checks(RecordRequestChecksCommand {
            repository_incarnation: store
                .repositories()
                .repository_record(&child.repo_id)
                .await
                .unwrap()
                .unwrap()
                .incarnation(),
            expected_canonical_main_oid: store
                .requests()
                .request_check_base(&child.repo_id)
                .await
                .unwrap(),
            evaluation: RequestCheckEvaluation::configuration_error(&context, "invalid checks", 11)
                .unwrap(),
            push_to_github: false,
        })
        .await
        .unwrap();
    let events = store.requests().request_events_for_tests().await.unwrap();
    let error = store
        .requests()
        .authorize_request_auto_merge(AuthorizeRequestAutoMergeCommand {
            request_id: child.id.clone(),
            actor_user_id: "user_owner".into(),
            expected_revision_id: revision.id,
            expected_head_oid: child.change().unwrap().head_oid.clone(),
            intent_id: "failed_child_intent".into(),
            event_id: "failed_child_authorization".into(),
            now_unix: 12,
        })
        .await
        .unwrap_err();
    assert_eq!(error.kind, crate::error::PostgresErrorKind::Conflict);
    assert!(
        store
            .requests()
            .request_auto_merge_intent(&child.id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.requests().request_events_for_tests().await.unwrap(),
        events
    );
}
