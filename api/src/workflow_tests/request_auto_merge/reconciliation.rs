use super::*;
use crate::use_cases::request_auto_merge::AutoMergeActor;
use scope_domain::requests::RequestActorRole;
use scope_product_analytics::EventSource;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconciliation_retries_a_transient_check_evaluation_failure() {
    let fixture = native_request("public").await;
    let (state, request_id, request_head) = (
        &fixture.native.state,
        fixture.request_id.clone(),
        fixture.head.clone(),
    );
    let revision = state
        .metadata
        .requests()
        .latest_request_revision(&request_id)
        .await
        .unwrap()
        .unwrap();
    state
        .metadata
        .requests()
        .forget_request_check_evaluations_for_tests(&request_id)
        .await
        .unwrap();
    state
        .metadata
        .admin()
        .execute_for_tests(
            "CREATE FUNCTION refuse_check_evaluation() RETURNS trigger AS $$
             BEGIN
                 RAISE EXCEPTION 'check evaluation storage is unavailable';
             END $$ LANGUAGE plpgsql;
             CREATE TRIGGER refuse_check_evaluation
             BEFORE INSERT ON scope_request_check_evaluations
             FOR EACH ROW EXECUTE FUNCTION refuse_check_evaluation();",
        )
        .await
        .unwrap();
    crate::use_cases::request_auto_merge::authorize(
        state,
        &request_id,
        AutoMergeActor {
            user_id: &test_owner_id(),
            role: RequestActorRole::Owner,
            source: EventSource::Web,
        },
        revision.id,
        request_head.clone(),
    )
    .await
    .unwrap();
    assert!(
        state
            .metadata
            .requests()
            .request_check_evaluation(&request_id, &request_head)
            .await
            .unwrap()
            .is_none()
    );

    let first_attempt = unix_now();
    assert_eq!(reconcile(state, first_attempt).await, 1);
    assert!(
        state
            .metadata
            .requests()
            .request_check_evaluation(&request_id, &request_head)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(reconcile(state, first_attempt + 5).await, 0);
    state
        .metadata
        .admin()
        .execute_for_tests(
            "DROP TRIGGER refuse_check_evaluation ON scope_request_check_evaluations",
        )
        .await
        .unwrap();
    assert_eq!(reconcile(state, first_attempt + 10).await, 1);
    assert!(
        state
            .metadata
            .requests()
            .request_check_evaluation(&request_id, &request_head)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        state
            .metadata
            .requests()
            .request_auto_merge_intent(&request_id)
            .await
            .unwrap()
            .unwrap()
            .status,
        scope_domain::requests::RequestAutoMergeIntentStatus::Fulfilled
    );
    assert_eq!(
        fixture.native.main_file("/auto-merge.txt").await,
        Some(b"merge this head\n".to_vec())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconciliation_stops_when_the_authorizing_member_loses_access() {
    let mut fixture = native_request("private").await;
    let recording = fixture.record();
    let (state, request_id, request_head) = (
        &fixture.native.state,
        fixture.request_id.clone(),
        fixture.head.clone(),
    );
    let member_id = "user_auto_merge_member";
    state
        .metadata
        .auth()
        .insert_user_for_tests(test_user(
            member_id,
            "auto-merge-member",
            "member@example.com",
        ))
        .await
        .unwrap();
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, |repo| {
            repo.collaboration.members.push(test_repository_member(
                TEST_REPO_ID,
                member_id,
                RepositoryMemberPermissions::read_only(
                    scope_domain::views::ViewId::parse("private").unwrap(),
                ),
            ));
        })
        .await
        .unwrap();
    let revision = state
        .metadata
        .requests()
        .latest_request_revision(&request_id)
        .await
        .unwrap()
        .unwrap();
    state
        .metadata
        .requests()
        .forget_request_check_evaluations_for_tests(&request_id)
        .await
        .unwrap();
    crate::use_cases::request_auto_merge::authorize(
        state,
        &request_id,
        AutoMergeActor {
            user_id: member_id,
            role: RequestActorRole::Member,
            source: EventSource::Cli,
        },
        revision.id.clone(),
        request_head.clone(),
    )
    .await
    .unwrap();

    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, |repo| {
            repo.collaboration
                .members
                .retain(|member| member.user_id != member_id);
        })
        .await
        .unwrap();
    assert_eq!(reconcile(state, unix_now()).await, 1);
    let intent = state
        .metadata
        .requests()
        .request_auto_merge_intent(&request_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        intent.reason,
        Some(scope_domain::requests::RequestAutoMergeStopReason::AccessRevoked)
    );
    let stopped = recording
        .event_names()
        .iter()
        .position(|name| *name == "request:auto_merge_stop")
        .unwrap();
    assert_eq!(
        recording.property(stopped, "stop_reason"),
        Some("access_revoked".into())
    );
    assert_eq!(
        recording.property(stopped, "source"),
        Some("auto_merge".into())
    );

    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, |repo| {
            repo.collaboration.members.push(test_repository_member(
                TEST_REPO_ID,
                member_id,
                RepositoryMemberPermissions::read_only(
                    scope_domain::views::ViewId::parse("private").unwrap(),
                ),
            ));
        })
        .await
        .unwrap();
    crate::use_cases::request_auto_merge::authorize(
        state,
        &request_id,
        AutoMergeActor {
            user_id: member_id,
            role: RequestActorRole::Member,
            source: EventSource::Cli,
        },
        revision.id.clone(),
        request_head.clone(),
    )
    .await
    .unwrap();
    let removed = api_request(
        fixture.app(),
        "DELETE",
        &format!("/v1/repos/{TEST_REPO_ID}/members/{member_id}"),
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(removed.status(), StatusCode::OK);
    assert_eq!(
        recorded_stop_reasons(&recording),
        ["access_revoked", "access_revoked"]
    );
    assert_eq!(reconcile(state, unix_now()).await, 0);
    assert!(
        state
            .metadata
            .requests()
            .request_check_evaluation(&request_id, &request_head)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(fixture.native.main_file("/auto-merge.txt").await, None);
}
