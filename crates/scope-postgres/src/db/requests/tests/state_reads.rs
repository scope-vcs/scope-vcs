use super::*;
use crate::error::PostgresErrorKind;

async fn submitted_public_request() -> MetadataStore {
    let store = postgres_store();
    start_public_request(&store).await;
    crate::db::test_support::request_fixtures::submitted(
        &store.requests(),
        scope_domain::requests::SubmitRequestInput {
            request_id: "req_1".into(),
            actor_user_id: "user_public".into(),
            event_id: "submitted".into(),
            now_unix: 5,
        },
    )
    .await;
    store
}

async fn anonymous_errors(store: &MetadataStore) -> Vec<String> {
    let mut messages = Vec::new();
    for id in ["req_1", "missing"] {
        if let Err(error) = store
            .requests()
            .request_state_snapshot("owner", "repo", id, None)
            .await
        {
            assert_eq!(error.kind, PostgresErrorKind::NotFound, "{}", error.message);
            messages.push(error.message);
        }
    }
    messages
}

async fn execute(store: &MetadataStore, sql: &str) {
    store.admin().execute_for_tests(sql).await.unwrap();
}

#[tokio::test]
async fn public_state_reads_hide_repositories_without_public_files_under_the_current_policy() {
    let store = submitted_public_request().await;
    let anonymous_errors = || anonymous_errors(&store);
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

#[tokio::test]
async fn public_state_reads_hide_public_zone_files_after_the_policy_narrows_them_to_private() {
    let store = submitted_public_request().await;
    execute(
        &store,
        "INSERT INTO scope_vcs_path_versions
            (repo_id, zone_id, path, zone_seq, mode, object_id, size_bytes, deleted, is_latest)
         VALUES ('owner/repo', 'public', '/notes.txt', 1, 0, repeat('0', 64), 1, FALSE, TRUE);
         INSERT INTO scope_vcs_zone_frontiers (repo_id, zone_id, head_seq, policy_digest, updated_at_unix)
         VALUES ('owner/repo', 'public', 1, 'stale', 1)",
    )
    .await;
    assert_eq!(anonymous_errors(&store).await, ["request not found"]);

    execute(
        &store,
        "UPDATE scope_repositories
         SET repo_config = jsonb_set(repo_config, '{files,default}', '\"private\"')
         WHERE id = 'owner/repo'",
    )
    .await;

    assert_eq!(
        anonymous_errors(&store).await,
        ["repo not found", "repo not found"]
    );
}

#[tokio::test]
async fn public_state_reads_refuse_unreadable_repositories_before_loading_the_request() {
    let store = submitted_public_request().await;
    execute(
        &store,
        "INSERT INTO scope_vcs_path_versions
            (repo_id, zone_id, path, zone_seq, mode, object_id, size_bytes, deleted, is_latest)
         VALUES ('owner/repo', 'public', '/notes.txt', 1, 0, repeat('0', 64), 1, FALSE, TRUE)",
    )
    .await;
    assert_eq!(anonymous_errors(&store).await, ["request not found"]);
    execute(
        &store,
        "ALTER TABLE scope_request_invitees RENAME TO scope_request_invitees_hidden",
    )
    .await;

    for refusal in [
        "UPDATE scope_repositories SET publication_state = 'AwaitingFirstPush'
         WHERE id = 'owner/repo'",
        "UPDATE scope_repositories
         SET publication_state = 'Ready',
             repo_config = jsonb_set(repo_config, '{views,0,readers}', '\"assigned\"')
         WHERE id = 'owner/repo'",
    ] {
        execute(&store, refusal).await;
        assert_eq!(
            anonymous_errors(&store).await,
            ["repo not found", "repo not found"],
            "{refusal}"
        );
    }
}
