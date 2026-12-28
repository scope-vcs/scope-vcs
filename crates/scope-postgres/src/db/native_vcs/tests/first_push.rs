use super::*;
use scope_domain::github::connection::ConnectGitHubRepository;

fn change(path: &str, head: u64) -> NativeCommit {
    commit(
        vec![zone_commit("public", head, vec![upsert(path, b"rules")])],
        vec![inline("public", b"rules")],
    )
}

async fn set_state(store: &MetadataStore, state: &str) {
    let update = format!("UPDATE scope_repositories SET publication_state = '{state}'");
    store.db.execute_unprepared(&update).await.unwrap();
}

async fn add_maintainer(store: &MetadataStore) {
    store
        .db
        .execute_unprepared(
            "INSERT INTO scope_users (id, handle, email, email_verified)
                VALUES ('maintainer', 'maintainer', 'maintainer@example.test', TRUE);
             INSERT INTO scope_repository_members
                (repo_id, user_id, permissions, created_at_unix, updated_at_unix)
                VALUES ('owner/repo', 'maintainer',
                    '{\"view\": \"private\", \"can_push\": true, \"can_change_file_visibility\": true}', 1, 1)",
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn publishing_agent_files_rechecks_that_the_author_owns_the_repository() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    add_maintainer(&store).await;
    for (head, state) in [(0, "AwaitingFirstPush"), (1, "Ready")] {
        set_state(&store, state).await;
        for author in ["maintainer", "stranger"] {
            let mut refused = change("/CLAUDE.md", head);
            refused.author_id = author.into();
            let refused = vcs.commit_push(refused, None, None).await.err().unwrap();
            assert_eq!(refused.kind, PostgresErrorKind::PermissionDenied);
        }
        let landed = vcs.commit_push(change("/CLAUDE.md", head), None, None);
        assert_eq!(landed.await.unwrap().response.merged_paths, 1);
    }
    let mut root = change("/AGENTS.md", 2);
    root.author_id = "maintainer".into();
    vcs.commit_push(root, None, None).await.unwrap();
}

#[tokio::test]
async fn github_brings_agent_files_only_into_a_repository_without_changes() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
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
    let reachable = async || Ok::<_, crate::error::PostgresError>(true);
    let connected = store
        .repositories()
        .connect_github_repository(connect, reachable)
        .await;
    connected.unwrap();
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
    let claim = GitHubMainClaim {
        repo_id: REPO,
        incarnation_id: INCARNATION,
        github_repository_id: 42,
        claim_token: "claim",
    };
    let git_oid = "a".repeat(40);
    let landing = GitHubMainLanding::MergeParent { git_oid: &git_oid };
    let refuse = async |brought: NativeCommit, head| {
        let current = BTreeMap::from([(zone("public"), head)]);
        let landed = vcs.commit_github_main(claim, &brought, &current, landing);
        let refused = landed.await.err().unwrap();
        assert!(refused.to_string().contains("first push"), "{refused}");
    };
    add_maintainer(&store).await;
    set_state(&store, "AwaitingFirstPush").await;
    for author in ["maintainer", "github:owner"] {
        let mut brought = change("/CLAUDE.md", 0);
        brought.author_id = author.into();
        refuse(brought, 0).await;
    }
    vcs.commit_push(change("/README.md", 0), None, None)
        .await
        .unwrap();
    for state in ["Ready", "AwaitingFirstPush"] {
        set_state(&store, state).await;
        refuse(change("/CLAUDE.md", 1), 1).await;
    }
}
