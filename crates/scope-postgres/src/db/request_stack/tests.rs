use super::*;
use crate::db::MetadataStore;
use crate::db::locks::{RepositoryLock, lock_repository};
use scope_domain::{
    requests::{
        RecordRequestRevisionInput, RequestActorRole, RequestAutoMergeStopReason,
        RequestRevisionGitFacts, RequestStackStatus, StartRequestInput,
    },
    views::ViewId,
};
use sea_orm::TransactionTrait;

async fn load(store: &MetadataStore, id: &str) -> Request {
    store.requests().request_by_id(id).await.unwrap().unwrap()
}

fn input(request: &Request, head: &str, event: &str, now: u64) -> RecordRequestRevisionInput {
    let encoded = if head.len() == 40 && head.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        head.to_string()
    } else {
        use sha2::{Digest, Sha256};
        Sha256::digest(head.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()[..40]
            .to_string()
    };
    let head = encoded.as_str();
    RecordRequestRevisionInput {
        new_base: None,
        new_base_stack_depth: None,
        request_id: request.id.clone(),
        actor_user_id: "user_owner".into(),
        expected_old_head_oid: Some(request.change().unwrap().head_oid.clone()),
        new_head_oid: head.into(),
        git_facts: RequestRevisionGitFacts {
            contains_old_head: true,
            contained_main_oid: None,
            contained_main_descends_from_base: false,
        },
        event_id: event.into(),
        body: None,
        now_unix: now,
    }
}

async fn parent_facts(
    store: &MetadataStore,
    request: &Request,
) -> Option<RequestBasePublicationFacts> {
    let RequestBase::Request { request_id, .. } = &request.change().unwrap().base else {
        return None;
    };
    let parent = load(store, request_id).await;
    let revision = store
        .requests()
        .latest_request_revision(request_id)
        .await
        .unwrap()
        .unwrap();
    Some(RequestBasePublicationFacts::Request(
        RequestParentPublicationFacts {
            request_id: parent.id.clone(),
            revision_id: revision.id,
            head_oid: parent.change().unwrap().head_oid.clone(),
            base_version: parent.change().unwrap().base_version,
            parent_contains_pin: true,
            child_contains_pin: true,
            expected_repo_change_version: store
                .repositories()
                .repository_record(&request.repo_id)
                .await
                .unwrap()
                .unwrap()
                .change_version,
        },
    ))
}

async fn start(store: &MetadataStore, id: &str, base: RequestBase, now: u64) -> Request {
    store
        .requests()
        .start_request(StartRequestInput {
            id: id.into(),
            repo_id: "owner/repo".into(),
            name: id.into(),
            author_user_id: "user_owner".into(),
            title: None,
            author_role: RequestActorRole::Owner,
            author_view: ViewId::parse("private").unwrap(),
            view: ViewId::parse("private").unwrap(),
            base,
            main_ancestor_oid: "base".into(),
            event_id: format!("start_{id}"),
            now_unix: now,
        })
        .await
        .unwrap();
    let request = load(store, id).await;
    let mutation = store
        .requests()
        .record_request_revision_with_stack(
            input(
                &request,
                &format!("head_{id}"),
                &format!("revision_{id}"),
                now + 1,
            ),
            request.change().unwrap().base_version,
            parent_facts(store, &request).await,
            Vec::new(),
        )
        .await
        .unwrap();
    crate::db::test_support::request_fixtures::submitted(
        &store.requests(),
        scope_domain::requests::SubmitRequestInput {
            request_id: id.into(),
            actor_user_id: "user_owner".into(),
            event_id: format!("submit_{id}"),
            now_unix: now + 2,
        },
    )
    .await;
    load(store, &mutation.request.id).await
}

async fn pin(store: &MetadataStore, parent: &Request) -> RequestBase {
    RequestBase::Request {
        request_id: parent.id.clone(),
        revision_id: store
            .requests()
            .latest_request_revision(&parent.id)
            .await
            .unwrap()
            .unwrap()
            .id,
        head_oid: parent.change().unwrap().head_oid.clone(),
    }
}

fn fact(parent_head_oid: &str, child: &Request, contains: bool) -> RequestStackChildFacts {
    RequestStackChildFacts {
        parent_head_oid: parent_head_oid.to_string(),
        request_id: child.id.clone(),
        head_oid: child.change().unwrap().head_oid.clone(),
        base_version: child.change().unwrap().base_version,
        parent_contains_pin: contains,
        main_contains_pin: true,
        contained_main_oid: None,
        accepted_view_main_oid: None,
        contained_main_descends_from_ancestor: false,
    }
}

#[tokio::test]
async fn containing_merge_retargets_atomically_without_replacing_child_revision() {
    let store = super::super::requests::tests::postgres_store();
    let parent = start(
        &store,
        "parent",
        RequestBase::Main {
            review_base_oid: "base".into(),
        },
        2,
    )
    .await;
    let child = start(&store, "child", pin(&store, &parent).await, 6).await;
    let grandchild = start(&store, "grandchild", pin(&store, &child).await, 10).await;
    let revision = store
        .requests()
        .latest_request_revision(&child.id)
        .await
        .unwrap()
        .unwrap();
    let context =
        scope_domain::requests::RequestCheckContext::for_revision(&child, &revision).unwrap();
    let evaluation =
        scope_domain::requests::RequestCheckEvaluation::no_checks(&context, 13).unwrap();
    store
        .requests()
        .record_request_checks(crate::db::RecordRequestChecksCommand {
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
            evaluation: evaluation.clone(),
            push_to_github: false,
        })
        .await
        .unwrap();
    let merged = scope_domain::requests::merge_request(
        &parent,
        scope_domain::requests::MergeRequestInput {
            request_id: parent.id.clone(),
            actor_user_id: "user_owner".into(),
            actor_is_maintainer: true,
            landing: scope_domain::requests::MergeRequestLanding::NativeMerge,
            merged_head_oid: parent.change().unwrap().head_oid.clone(),
            merged_main_oid: "landed_main".into(),
            merged_onto_main_oid: None,
            merged_event_id: "merge".into(),
            now_unix: 14,
        },
    )
    .unwrap();
    let tx = store.db.begin().await.unwrap();
    lock_repository(&tx, &parent.repo_id, RepositoryLock::Lifecycle)
        .await
        .unwrap();
    lock_graph(&tx, &parent, None).await.unwrap();
    super::super::request_lifecycle_effects::persist_lifecycle_mutation(
        &tx,
        &merged.request,
        &merged.events,
    )
    .await
    .unwrap();
    let mut stale = fact(&parent.change().unwrap().head_oid, &child, true);
    stale.base_version += 1;
    assert!(
        retarget_children(
            &tx,
            &merged.request,
            &[stale],
            &Views::builtin(),
            14,
            &mut Vec::new(),
        )
        .await
        .is_err()
    );
    tx.rollback().await.unwrap();
    assert_eq!(
        load(&store, "parent").await.state(),
        scope_domain::requests::RequestState::Open
    );
    let tx = store.db.begin().await.unwrap();
    lock_repository(&tx, &parent.repo_id, RepositoryLock::Lifecycle)
        .await
        .unwrap();
    lock_graph(&tx, &parent, None).await.unwrap();
    super::super::request_lifecycle_effects::persist_lifecycle_mutation(
        &tx,
        &merged.request,
        &merged.events,
    )
    .await
    .unwrap();
    retarget_children(
        &tx,
        &merged.request,
        &[fact(&parent.change().unwrap().head_oid, &child, true)],
        &Views::builtin(),
        14,
        &mut Vec::new(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let retargeted = load(&store, "child").await;
    assert_eq!(
        retargeted.change().unwrap().base,
        RequestBase::Main {
            review_base_oid: parent.change().unwrap().head_oid.clone()
        }
    );
    assert_eq!(
        retargeted.change().unwrap().base_version,
        child.change().unwrap().base_version + 1
    );
    assert_eq!(
        retargeted.change().unwrap().head_oid,
        child.change().unwrap().head_oid
    );
    assert_eq!(retargeted.change().unwrap().stack_depth, 1);
    let retained = store
        .requests()
        .request_check_evaluation(&child.id, &child.change().unwrap().head_oid)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(retained.id, evaluation.id);
    assert_eq!(retained.revision_id, evaluation.revision_id);
    assert_eq!(retained.tested_oid, evaluation.tested_oid);
    assert_eq!(
        retained.base_version,
        retargeted.change().unwrap().base_version
    );
    assert!(retained.matches_request(&retargeted));
    assert_eq!(
        load(&store, &grandchild.id)
            .await
            .change()
            .unwrap()
            .stack_depth,
        2
    );
    assert_eq!(
        store
            .requests()
            .latest_request_revision(&child.id)
            .await
            .unwrap()
            .unwrap(),
        revision
    );
}

mod reparent;
