use super::*;
use crate::db::request_rows::public_draft_count;

#[tokio::test]
async fn draft_admission_counts_only_public_actor_drafts() {
    let store = postgres_store();
    let initial = store
        .requests()
        .start_request(public_start_input())
        .await
        .unwrap()
        .request;
    for state in ["draft", "member", "open", "closed", "merged"] {
        let mut request = initial.clone();
        request.id = format!("count_{state}");
        request.change_mut().unwrap().branch_name = format!("count-{state}");
        if state == "member" {
            request.author_role = RequestActorRole::Member;
        }
        if matches!(state, "open" | "closed" | "merged") {
            request =
                scope_domain::requests::Request::restore(scope_domain::requests::StoredRequest {
                    lifecycle: scope_domain::requests::RequestLifecycle {
                        submitted_at_unix: Some(3),
                        ..request.lifecycle().clone()
                    },
                    updated_at_unix: 3,
                    ..request.stored()
                })
                .unwrap();
        }
        if state == "closed" {
            request =
                scope_domain::requests::Request::restore(scope_domain::requests::StoredRequest {
                    lifecycle: scope_domain::requests::RequestLifecycle {
                        closed_at_unix: Some(4),
                        closed_by_user_id: Some("user_owner".into()),
                        ..request.lifecycle().clone()
                    },
                    updated_at_unix: 4,
                    ..request.stored()
                })
                .unwrap();
        }
        if state == "merged" {
            request =
                scope_domain::requests::Request::restore(scope_domain::requests::StoredRequest {
                    lifecycle: scope_domain::requests::RequestLifecycle {
                        merged_at_unix: Some(4),
                        merged_by_user_id: Some("user_owner".into()),
                        merged_head_oid: Some("merged-head".into()),
                        merged_main_oid: Some("merged-main".into()),
                        ..request.lifecycle().clone()
                    },
                    updated_at_unix: 4,
                    ..request.stored()
                })
                .unwrap();
        }
        crate::db::request_rows::insert_request_row(
            store.db.as_ref(),
            &request,
            &scope_domain::views::Views::builtin(),
        )
        .await
        .unwrap();
    }
    for (repo, user, expected) in [
        ("owner/repo", "user_public", 2),
        ("owner/repo", "user_owner", 0),
        ("other/repo", "user_public", 0),
    ] {
        assert_eq!(
            public_draft_count(store.db.as_ref(), repo, user)
                .await
                .unwrap(),
            expected
        );
    }
    let mut third = public_start_input();
    third.id = "third_draft".into();
    third.name = "third-draft".into();
    third.event_id = "third_event".into();
    store.requests().start_request(third).await.unwrap();
    let mut fourth = public_start_input();
    fourth.id = "fourth_draft".into();
    fourth.name = "fourth-draft".into();
    fourth.event_id = "fourth_event".into();
    let error = store.requests().start_request(fourth).await.unwrap_err();
    assert_eq!(error.kind, crate::error::PostgresErrorKind::Conflict);
    assert!(error.message.contains("cannot have more than"));
}
