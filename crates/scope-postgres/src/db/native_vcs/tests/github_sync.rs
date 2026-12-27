use super::*;

#[tokio::test]
async fn bringing_in_github_main_never_deadlocks_with_a_push_or_a_merge() {
    use crate::db::locks::{
        RepositoryLock, backend_pid, lock_repository, wait_for_transaction_waiter,
    };
    use scope_domain::github::connection::ConnectGitHubRepository;

    let store = store_with_repo().await;
    let connect = ConnectGitHubRepository {
        repository_id: REPO.to_string(),
        installation_id: 7,
        github_repository_id: 42,
        github_full_name: "octo/checks".to_string(),
        github_private: true,
        acknowledge_public: false,
        sends_nothing: false,
        run_import_count: 0,
        user_id: "owner".to_string(),
        now_unix: 1,
    };
    let repositories = store.repositories();
    let reachable = async || Ok::<_, crate::error::PostgresError>(true);
    let connected = repositories.connect_github_repository(connect, reachable);
    connected.await.unwrap();
    store
        .db
        .execute_unprepared(
            "INSERT INTO scope_github_main_syncs (repo_id, github_repository_id,
                enabled_by_user_id, state, attempts, run_again, next_attempt_at_unix,
                queued_at_unix, lease_until_unix, claim_token)
             VALUES ('owner/repo', 42, 'owner', 'running', 1, FALSE, 1, 1, 9999999999, 'claim')",
        )
        .await
        .unwrap();
    let vcs = store.native_vcs();
    let claim = GitHubMainClaim {
        repo_id: REPO,
        incarnation_id: INCARNATION,
        github_repository_id: 42,
        claim_token: "claim",
    };
    let at = NativeMainPosition {
        zone_seqs: Default::default(),
        repo_seq: 1,
    };
    let git_oid = "a".repeat(40);
    let landing = GitHubMainLanding::MergeParent { git_oid: &git_oid };
    let connection =
        "SELECT 1 FROM scope_github_connections WHERE repo_id = 'owner/repo' FOR UPDATE";

    let merge = store.db.begin().await.unwrap();
    lock_repository(&merge, REPO, RepositoryLock::MainWrite)
        .await
        .unwrap();
    merge.execute_unprepared(connection).await.unwrap();
    let pid = backend_pid(&merge).await;
    let finish = async {
        wait_for_transaction_waiter(&store, pid).await;
        commit::lock_repository(&merge, REPO).await.unwrap();
        merge.commit().await.unwrap();
    };
    let (moved, ()) = tokio::join!(vcs.link_github_main(claim, &at, landing, 1), finish);
    assert!(moved.unwrap());

    let push = store.db.begin().await.unwrap();
    commit::lock_repository(&push, REPO).await.unwrap();
    let pid = backend_pid(&push).await;
    let finish = async {
        wait_for_transaction_waiter(&store, pid).await;
        push.execute_unprepared(
            "DELETE FROM scope_github_connections WHERE repo_id = 'owner/repo'",
        )
        .await
        .unwrap();
        push.commit().await.unwrap();
    };
    let (linked, ()) = tokio::join!(vcs.link_github_main(claim, &at, landing, 1), finish);
    assert!(!linked.unwrap());
}
