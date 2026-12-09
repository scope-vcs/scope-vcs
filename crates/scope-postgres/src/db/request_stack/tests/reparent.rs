use super::*;
use crate::db::AuthorizeRequestAutoMergeCommand;
use scope_domain::requests::RequestAutoMergeIntentStatus;

mod concurrency;
mod fixtures;
use fixtures::*;

#[tokio::test]
async fn reparenting_main_request_commits_revision_and_ends_evidence_and_intent() {
    for same_head in [false, true] {
        let store = crate::db::requests::tests::postgres_store();
        let parent = start(&store, "parent", main_base(), 2).await;
        let child = start(&store, "child", main_base(), 6).await;
        let main = "a".repeat(40);
        set_main(&store, &main).await;
        let mut publication = input(&child, &"b".repeat(40), "checked_revision", 9);
        publication.git_facts.contained_main_oid = Some(main);
        publication.git_facts.contained_main_descends_from_base = true;
        let child = store
            .requests()
            .record_request_revision_with_stack(
                publication,
                child.change().unwrap().base_version,
                None,
                Vec::new(),
            )
            .await
            .unwrap()
            .request;
        let original = store
            .requests()
            .latest_request_revision(&child.id)
            .await
            .unwrap()
            .unwrap();
        let evaluation = seed_checks(&store, &child, 10).await;
        store
            .requests()
            .authorize_request_auto_merge(AuthorizeRequestAutoMergeCommand {
                request_id: child.id.clone(),
                actor_user_id: "user_owner".into(),
                expected_revision_id: original.id.clone(),
                expected_head_oid: child.change().unwrap().head_oid.clone(),
                intent_id: "before_reparent".into(),
                event_id: "enable_before_reparent".into(),
                now_unix: 11,
            })
            .await
            .unwrap();
        let child = load(&store, &child.id).await;
        let base = pin(&store, &parent).await;
        let facts = selected_parent_facts(&store, &child, &base).await;
        let mut publication = input(
            &child,
            if same_head {
                &child.change().unwrap().head_oid
            } else {
                "reparented_head"
            },
            "reparent",
            12,
        );
        publication.new_base = Some(base.clone());
        let accepted = publish(&store, &child, publication, facts, same_head)
            .await
            .unwrap();
        assert_eq!(accepted.request.change().unwrap().base, base);
        assert_eq!(
            accepted.request.change().unwrap().base_version,
            child.change().unwrap().base_version + 1
        );
        assert_eq!(accepted.request.change().unwrap().stack_depth, 2);
        assert_eq!(
            accepted.request.change().unwrap().stack_status,
            RequestStackStatus::WaitingForParent
        );
        assert_eq!(accepted.revision.base, base);
        assert_eq!(
            accepted.revision.base_version,
            accepted.request.change().unwrap().base_version
        );
        assert_ne!(accepted.revision.id, original.id);
        let saved = store
            .requests()
            .request_revision(&child.id, &original.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(saved, original);
        let row = entities::request::Entity::find_by_id(&child.id)
            .one(store.db.as_ref())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.current_check_evaluation_id, None);
        let historical_evaluation =
            entities::request_check_evaluation::Entity::find_by_id(&evaluation.id)
                .one(store.db.as_ref())
                .await
                .unwrap()
                .unwrap()
                .try_into_domain()
                .unwrap();
        assert_eq!(historical_evaluation, evaluation);
        let intent = store
            .requests()
            .request_auto_merge_intent(&child.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(intent.status, RequestAutoMergeIntentStatus::Stopped);
        assert_eq!(
            intent.reason,
            Some(RequestAutoMergeStopReason::RequestChanged)
        );
        assert_eq!(
            accepted.stopped_auto_merges,
            [scope_domain::requests::StoppedAutoMergeIntent {
                repository_incarnation_id: "repoi_test".into(),
                request_id: child.id.clone(),
                reason: RequestAutoMergeStopReason::RequestChanged,
            }]
        );
    }
}

#[tokio::test]
async fn explicit_main_publication_rejects_stale_or_incomplete_main_evidence() {
    for same_head in [false, true] {
        let store = crate::db::requests::tests::postgres_store();
        let parent = start(&store, "parent", main_base(), 2).await;
        let child = start(&store, "child", pin(&store, &parent).await, 6).await;
        let selected = "e".repeat(40);
        set_main(&store, &"f".repeat(40)).await;
        let mut publication = input(
            &child,
            if same_head {
                &child.change().unwrap().head_oid
            } else {
                "main_rebased_head"
            },
            "select_main",
            10,
        );
        publication.new_base = Some(RequestBase::Main {
            review_base_oid: selected.clone(),
        });
        publication.git_facts.contained_main_oid = Some(selected.clone());
        publication.git_facts.contained_main_descends_from_base = true;
        let facts = Some(RequestBasePublicationFacts::Main {
            main_head_oid: selected.clone(),
            child_contains_main: true,
            expected_repo_change_version: store
                .repositories()
                .repository_record(&child.repo_id)
                .await
                .unwrap()
                .unwrap()
                .change_version,
        });
        let error = publish(
            &store,
            &child,
            publication.clone(),
            facts.clone(),
            same_head,
        )
        .await
        .unwrap_err();
        assert_eq!(error.kind, crate::error::PostgresErrorKind::Conflict);
        set_main(&store, &selected).await;
        let mut cases = Vec::new();
        cases.push((publication.clone(), None));
        let mut absent = publication.clone();
        absent.git_facts.contained_main_oid = None;
        cases.push((absent, facts.clone()));
        let mut backward = publication.clone();
        backward.git_facts.contained_main_descends_from_base = false;
        cases.push((backward, facts.clone()));
        cases.push((
            publication.clone(),
            Some(RequestBasePublicationFacts::Main {
                main_head_oid: selected.clone(),
                child_contains_main: false,
                expected_repo_change_version: store
                    .repositories()
                    .repository_record(&child.repo_id)
                    .await
                    .unwrap()
                    .unwrap()
                    .change_version,
            }),
        ));
        let Some(RequestBasePublicationFacts::Main {
            expected_repo_change_version,
            ..
        }) = &facts
        else {
            unreachable!()
        };
        cases.push((
            publication.clone(),
            Some(RequestBasePublicationFacts::Main {
                main_head_oid: selected.clone(),
                child_contains_main: true,
                expected_repo_change_version: expected_repo_change_version + 1,
            }),
        ));
        for (publication, facts) in cases {
            let error = publish(&store, &child, publication, facts, same_head)
                .await
                .unwrap_err();
            assert_eq!(error.kind, crate::error::PostgresErrorKind::Conflict);
            assert_eq!(load(&store, &child.id).await, child);
        }
        let accepted = publish(&store, &child, publication, facts, same_head)
            .await
            .unwrap();
        assert_eq!(
            accepted.request.change().unwrap().base.review_base_oid(),
            selected
        );
    }
}

#[tokio::test]
async fn reparenting_rejects_changed_parent_and_cycles_without_committing() {
    let store = crate::db::requests::tests::postgres_store();
    let old = start(&store, "old-parent", main_base(), 2).await;
    let parent = start(&store, "new-parent", main_base(), 6).await;
    let child = start(&store, "child", pin(&store, &old).await, 10).await;
    let descendant = start(&store, "descendant", pin(&store, &child).await, 14).await;
    let base = pin(&store, &parent).await;
    let mut publication = input(&child, "reparented_head", "reparent_rejected", 18);
    publication.new_base = Some(base.clone());
    let facts = selected_parent_facts(&store, &child, &base).await.unwrap();
    let mut cases = Vec::new();
    for field in ["head", "version", "revision", "repository_version"] {
        let RequestBasePublicationFacts::Request(mut changed) = facts.clone() else {
            unreachable!()
        };
        match field {
            "head" => changed.head_oid = "e".repeat(40),
            "version" => changed.base_version += 1,
            "repository_version" => changed.expected_repo_change_version += 1,
            _ => changed.revision_id = "missing_revision".into(),
        }
        cases.push((base.clone(), RequestBasePublicationFacts::Request(changed)));
    }
    let cycle_base = pin(&store, &descendant).await;
    cases.push((
        cycle_base.clone(),
        selected_parent_facts(&store, &child, &cycle_base)
            .await
            .unwrap(),
    ));
    for (base, facts) in cases {
        let mut publication = publication.clone();
        publication.new_base = Some(base);
        let child_facts = vec![fact(&publication.new_head_oid, &descendant, true)];
        let error = store
            .requests()
            .record_request_revision_with_stack(
                publication,
                child.change().unwrap().base_version,
                Some(facts),
                child_facts,
            )
            .await
            .unwrap_err();
        assert_eq!(error.kind, crate::error::PostgresErrorKind::Conflict);
        assert_eq!(load(&store, &child.id).await, child);
    }
    crate::db::test_support::request_fixtures::closed(
        &store.requests(),
        scope_domain::requests::CloseRequestInput {
            actor_is_maintainer: true,
            reason: None,
            request_id: parent.id,
            actor_user_id: "user_owner".into(),
            event_id: "close_new_parent".into(),
            now_unix: 19,
        },
    )
    .await;
    let child_facts = vec![fact(&publication.new_head_oid, &descendant, true)];
    let error = store
        .requests()
        .record_request_revision_with_stack(
            publication,
            child.change().unwrap().base_version,
            Some(facts),
            child_facts,
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind, crate::error::PostgresErrorKind::Conflict);
    assert_eq!(load(&store, &child.id).await, child);
}
