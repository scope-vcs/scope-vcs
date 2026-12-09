use super::*;
use crate::error::PostgresErrorKind;

#[tokio::test]
async fn public_state_reads_hide_repositories_without_public_files_under_the_current_policy() {
    let store = postgres_store();
    start_public_request(&store).await;
    let requests = store.requests();
    crate::db::test_support::request_fixtures::submitted(
        &requests,
        scope_domain::requests::SubmitRequestInput {
            request_id: "req_1".into(),
            actor_user_id: "user_public".into(),
            event_id: "submitted".into(),
            now_unix: 5,
        },
    )
    .await;
    let anonymous_errors = || async {
        let mut messages = Vec::new();
        for id in ["req_1", "missing"] {
            if let Err(error) = requests
                .request_state_snapshot("owner", "repo", id, None)
                .await
            {
                assert_eq!(error.kind, PostgresErrorKind::NotFound);
                messages.push(error.message);
            }
        }
        messages
    };
    assert_eq!(
        anonymous_errors().await,
        ["repo not found", "repo not found"]
    );
    store
        .admin()
        .execute_for_tests(
            "INSERT INTO scope_vcs_path_versions
                (repo_id, zone_id, path, zone_seq, mode, object_id, size_bytes, deleted, is_latest)
             VALUES ('owner/repo', 'private', '/notes.txt', 1, 0, repeat('0', 64), 1, FALSE, TRUE)",
        )
        .await
        .unwrap();
    assert_eq!(
        anonymous_errors().await,
        ["repo not found", "repo not found"]
    );
    store
        .admin()
        .execute_for_tests(
            "INSERT INTO scope_vcs_zone_frontiers (repo_id, zone_id, head_seq, policy_digest, updated_at_unix)
             VALUES ('owner/repo', 'private', 1, 'stale', 1)",
        )
        .await
        .unwrap();
    assert_eq!(anonymous_errors().await, ["request not found"]);
}
