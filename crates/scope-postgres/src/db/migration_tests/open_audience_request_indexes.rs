use super::*;
use scope_domain::{
    repo_config::{HistoryRewriteAction, RepoConfig},
    views::ViewId,
};

#[tokio::test]
async fn open_audience_follows_each_repository_anyone_view_and_configs_move_to_v4() {
    let (_target, db, _lease) = isolated_database().await;
    let previous_count = migrations::Migrator::migrations()
        .iter()
        .position(|migration| migration.name() == "m0127_open_audience_request_indexes")
        .unwrap();
    migrations::Migrator::up(db.as_ref(), Some(previous_count as u32))
        .await
        .unwrap();
    db.execute_unprepared(
        r#"
        INSERT INTO scope_users (id, handle, email, email_verified)
            VALUES ('views-owner', 'views-owner', 'views-owner@example.test', TRUE);
        INSERT INTO scope_repositories (
            id, owner_handle, name, owner_user_id, publication_state, change_version,
            content_version, repo_config, policy, incarnation_id
        ) VALUES
            ('views-owner/community', 'views-owner', 'community', 'views-owner', 'Ready', 1, 1,
                '{"kind":"scope.repo-config","version":3,
                  "views":[{"id":"maintainer","name":"Maintainers","includes":"all","readers":"assigned"},
                           {"id":"community","name":"Community","includes":[],"readers":"anyone"}],
                  "files":{"default":"maintainer","rules":[]},
                  "history":{"rewrites":[{"path":"/secrets/**","action":"redact-public-history"}]}}',
                '{}', 'repoi_community'),
            ('views-owner/vault', 'views-owner', 'vault', 'views-owner', 'Ready', 1, 1,
                '{"kind":"scope.repo-config","version":3,
                  "views":[{"id":"vault","name":"Vault","includes":"all","readers":"assigned"},
                           {"id":"public","name":"Partners","includes":[],"readers":"assigned"}],
                  "files":{"default":"vault","rules":[]}}',
                '{}', 'repoi_vault');
        INSERT INTO scope_requests (
            id, repo_id, name, author_user_id, author_role, audience, base_kind,
            review_base_oid, base_version, main_ancestor_oid, head_oid, stack_status,
            stack_depth, title, description_markdown, activity_version, created_at_unix,
            updated_at_unix
        )
        SELECT id, repo_id, id, 'views-owner', 'Owner', audience, 'Main', repeat('a',40), 1,
            repeat('a',40), repeat('b',40), 'main', 1, id, '', 1, 10, 10
        FROM (VALUES
            ('req-community', 'views-owner/community', 'community'),
            ('req-maintainer', 'views-owner/community', 'maintainer'),
            ('req-vault', 'views-owner/vault', 'vault'),
            ('req-partners', 'views-owner/vault', 'public')
        ) AS requests(id, repo_id, audience);
        "#,
    )
    .await
    .unwrap();

    migrations::Migrator::up(db.as_ref(), None).await.unwrap();

    let open = db
        .query_all_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT id FROM scope_requests WHERE is_open_audience ORDER BY id",
        ))
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.try_get::<String>("", "id").unwrap())
        .collect::<Vec<_>>();
    assert_eq!(open, ["req-community"]);

    let config = |repo_id: &'static str| {
        let db = db.clone();
        async move {
            let value = db
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT repo_config FROM scope_repositories WHERE id = $1",
                    [repo_id.into()],
                ))
                .await
                .unwrap()
                .unwrap()
                .try_get::<serde_json::Value>("", "repo_config")
                .unwrap();
            RepoConfig::parse_json(&serde_json::to_vec(&value).unwrap()).unwrap()
        }
    };
    let community = config("views-owner/community").await;
    assert_eq!(
        community.history.rewrites[0].action,
        HistoryRewriteAction::RedactHistory {
            to: ViewId::parse("maintainer").unwrap()
        }
    );
    assert!(
        config("views-owner/vault")
            .await
            .history
            .rewrites
            .is_empty()
    );

    for (dropped, created) in [
        (
            "idx_scope_requests_public_open_queue",
            "idx_scope_requests_open_audience_open_queue",
        ),
        (
            "idx_scope_requests_public_closed_queue",
            "idx_scope_requests_open_audience_closed_queue",
        ),
        (
            "idx_scope_requests_public_search",
            "idx_scope_requests_open_audience_search",
        ),
    ] {
        assert!(!relation_exists(db.as_ref(), dropped).await, "{dropped}");
        assert!(relation_exists(db.as_ref(), created).await, "{created}");
    }
    migrations::assert_exact_state(db.as_ref()).await.unwrap();
}
