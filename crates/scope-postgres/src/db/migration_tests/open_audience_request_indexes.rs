use super::*;
use crate::db::entities;
use scope_domain::{
    repo_config::{HistoryRewriteAction, RepoConfig, RepoConfigError},
    views::{ViewId, Views},
};
use sea_orm::EntityTrait;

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

#[tokio::test]
async fn cyclic_v3_views_migrate_and_load_but_new_configs_reject_the_cycle() {
    let (_target, db, _lease) = isolated_database().await;
    let previous_count = migrations::Migrator::migrations()
        .iter()
        .position(|migration| migration.name() == "m0127_open_audience_request_indexes")
        .unwrap();
    migrations::Migrator::up(db.as_ref(), Some(previous_count as u32))
        .await
        .unwrap();
    let acyclic = r#"[{"id":"maintainer","name":"Maintainers","includes":"all","readers":"assigned"},
                      {"id":"community","name":"Community","includes":[],"readers":"anyone"},
                      {"id":"agent","name":"Agent","includes":["community"],"readers":"assigned"},
                      {"id":"review","name":"Review","includes":[],"readers":"assigned"}]"#;
    let cyclic = r#"[{"id":"maintainer","name":"Maintainers","includes":"all","readers":"assigned"},
                     {"id":"community","name":"Community","includes":[],"readers":"anyone"},
                     {"id":"agent","name":"Agent","includes":["review"],"readers":"assigned"},
                     {"id":"review","name":"Review","includes":["agent","community"],"readers":"assigned"}]"#;
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        r#"
        INSERT INTO scope_users (id, handle, email, email_verified)
            VALUES ('cycle-owner', 'cycle-owner', 'cycle-owner@example.test', TRUE);
        "#,
        [],
    ))
    .await
    .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        r#"
        INSERT INTO scope_repositories (
            id, owner_handle, name, owner_user_id, publication_state, change_version,
            content_version, repo_config, policy, incarnation_id
        ) VALUES (
            'cycle-owner/loop', 'cycle-owner', 'loop', 'cycle-owner', 'Ready', 1, 1,
            jsonb_build_object(
                'kind', 'scope.repo-config',
                'version', 3,
                'views', $1::jsonb,
                'files', '{"rules":[]}'::jsonb
            ),
            '{"default":"maintainer","rules":[]}', 'repoi_loop'
        )
        "#,
        [cyclic.into()],
    ))
    .await
    .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        r#"
        INSERT INTO scope_visibility_change_sets (
            repo_id, id, ordinal, author_id, views_before, views_after
        ) VALUES ('cycle-owner/loop', 'vchg_loop', 0, 'cycle-owner', $1::jsonb, $2::jsonb)
        "#,
        [acyclic.into(), cyclic.into()],
    ))
    .await
    .unwrap();

    migrations::Migrator::up(db.as_ref(), None).await.unwrap();

    let row = entities::repository::Entity::find_by_id("cycle-owner/loop".to_string())
        .one(db.as_ref())
        .await
        .unwrap()
        .unwrap();
    let config: RepoConfig = crate::db::decode_json(row.repo_config.clone()).unwrap();
    assert_eq!(config.version, 4);
    assert!(matches!(
        config.validate(),
        Err(RepoConfigError::InvalidViews(error)) if error.message.ends_with("includes itself")
    ));
    let agent_labels = |views: &Views| {
        views
            .labels(&ViewId::parse("agent").unwrap())
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        agent_labels(&config.views),
        ["agent", "community", "review"]
    );

    let set = entities::visibility_change_set::Entity::find_by_id((
        "cycle-owner/loop".to_string(),
        "vchg_loop".to_string(),
    ))
    .one(db.as_ref())
    .await
    .unwrap()
    .unwrap();
    let before: Views = crate::db::decode_json(set.views_before.unwrap()).unwrap();
    let after: Views = crate::db::decode_json(set.views_after.unwrap()).unwrap();
    assert!(before.validate_acyclic().is_ok());
    assert_eq!(after, config.views);

    let repo = crate::db::repository_rows::repository_from_model(db.as_ref(), row)
        .await
        .unwrap();
    assert_eq!(repo.repo_config.views(), &config.views);
    assert_eq!(
        repo.visibility_change_sets[0]
            .views
            .as_ref()
            .map(|transition| agent_labels(&transition.after)),
        Some(vec!["agent".into(), "community".into(), "review".into()])
    );
    migrations::assert_exact_state(db.as_ref()).await.unwrap();
}
