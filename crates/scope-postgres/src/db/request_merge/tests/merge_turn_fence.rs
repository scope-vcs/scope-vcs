use super::*;

#[tokio::test]
async fn a_merge_turn_taken_over_after_it_expired_cannot_land_on_an_unmoved_main() {
    use sea_orm::ConnectionTrait;
    let store = merge_store().await;
    let prepared = merge_preparation(&store).await;
    let command = merge_command(&store, "user_owner", prepared).await;
    let stale = merge_turn(&store).await;
    store
        .db
        .execute_unprepared(
            "UPDATE scope_merge_turn_leases
                SET lease_until_unix = extract(epoch FROM now())::bigint - 1",
        )
        .await
        .unwrap();
    let current = merge_turn(&store).await;

    let error = store
        .requests()
        .merge_request_content(&stale, command.clone())
        .await
        .unwrap_err();

    assert_eq!(error.kind, crate::error::PostgresErrorKind::MergeTurnLost);
    assert!(!stale.is_held());
    assert!(current.is_held());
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
    let landed = store
        .requests()
        .merge_request_content(&current, command)
        .await
        .unwrap();
    assert_eq!(landed.git_head.head_oid, MERGED_HEAD);
    stale.release().await;
    current.release().await;
}
