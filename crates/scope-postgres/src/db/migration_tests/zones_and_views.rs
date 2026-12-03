use super::*;
use crate::db::entities;
use scope_domain::{
    content::{DEFAULT_GIT_FILE_MODE, SourceBlob},
    content_ref::ContentRef,
    policy::{LabelRule, ScopePath},
    projection::LogicalCommitOrigin,
    repo_config::HistoryRewriteAction,
    views::{ViewId, Views, ZoneId},
};
use sea_orm::EntityTrait;
use std::collections::BTreeSet;

#[tokio::test]
async fn v4_repositories_upgrade_through_projection_trees_into_zoned_views() {
    let (_target, db, _lease) = isolated_database().await;
    let previous_count = migrations::Migrator::migrations()
        .iter()
        .position(|migration| migration.name() == "m0128_projection_trees")
        .unwrap();
    migrations::Migrator::up(db.as_ref(), Some(previous_count as u32))
        .await
        .unwrap();
    db.execute_unprepared(
        r#"
        INSERT INTO scope_users (id, handle, email, email_verified)
            VALUES ('zones-owner', 'zones-owner', 'zones-owner@example.test', TRUE);
        INSERT INTO scope_repositories (
            id, owner_handle, name, owner_user_id, publication_state, change_version,
            content_version, repo_config, policy, incarnation_id
        ) VALUES ('zones-owner/mono', 'zones-owner', 'mono', 'zones-owner', 'Ready', 1, 1,
            '{"kind":"scope.repo-config","version":4,
              "views":[{"id":"private","name":"Private","includes":"all","readers":"assigned"},
                       {"id":"public","name":"Public","includes":[],"readers":"anyone"},
                       {"id":"lead","name":"Lead","includes":["frontend"],"readers":"assigned"},
                       {"id":"frontend","name":"Frontend","includes":["shared","public"],"readers":"assigned"},
                       {"id":"shared","name":"Shared","includes":[],"readers":"assigned"}],
              "files":{"default":"private","rules":[{"path":"/web/**","view":"frontend"}]},
              "history":{"rewrites":[{"path":"/secrets/**","action":{"kind":"redact-history","to":"shared"}}]}}',
            '{"default":"private","rules":[{"path":"/web/app.ts","view":"frontend"}]}',
            'repoi_mono');
        INSERT INTO scope_visibility_change_sets (
            repo_id, id, ordinal, author_id, views_before, views_after
        )
        SELECT id, 'vchg_cycle', 0, 'zones-owner',
            '[{"id":"private","name":"Private","includes":"all","readers":"assigned"},
              {"id":"public","name":"Public","includes":[],"readers":"anyone"},
              {"id":"agent","name":"Agent","includes":["review"],"readers":"assigned"},
              {"id":"review","name":"Review","includes":["agent","public"],"readers":"assigned"}]'::jsonb,
            repo_config->'views'
        FROM scope_repositories WHERE id = 'zones-owner/mono';
        "#,
    )
    .await
    .unwrap();
    let blob = SourceBlob {
        content_ref: ContentRef::git_blob("1111111111111111111111111111111111111111"),
        sha256: "a".repeat(64),
        git_oid: "1111111111111111111111111111111111111111".to_string(),
        git_file_mode: DEFAULT_GIT_FILE_MODE.to_string(),
        size_bytes: 6,
    };
    let origin = LogicalCommitOrigin::CanonicalPush {
        source_head_oid: "2222222222222222222222222222222222222222".to_string(),
    };
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO scope_logical_commits (
            repo_id, id, ordinal, origin, author_id, message, occurred_at_unix
         ) VALUES ('zones-owner/mono', 'rv_push_1', 0, $1::jsonb, 'zones-owner', 'initial', 10)",
        [serde_json::to_string(&origin).unwrap().into()],
    ))
    .await
    .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO scope_file_changes (
            repo_id, commit_id, ordinal, path, old_content, new_content, visibility
         ) VALUES ('zones-owner/mono', 'rv_push_1', 0, '/web/index.ts', NULL, $1::jsonb, 'frontend')",
        [serde_json::to_string(&blob).unwrap().into()],
    ))
    .await
    .unwrap();

    migrations::Migrator::up(db.as_ref(), None).await.unwrap();
    migrations::assert_exact_state(db.as_ref()).await.unwrap();

    let row = entities::repository::Entity::find_by_id("zones-owner/mono".to_string())
        .one(db.as_ref())
        .await
        .unwrap()
        .unwrap();
    let repo = crate::db::repository_rows::repository_from_model(db.as_ref(), row)
        .await
        .unwrap();
    let zone = |id: &str| ZoneId::parse(id).unwrap();
    let zones_of = |views: &Views, view: &str| {
        views
            .view_zones(&ViewId::parse(view).unwrap())
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>()
    };
    let views = repo.repo_config.views();
    assert!(repo.repo_config.validate().is_ok());
    assert_eq!(
        views.zones(),
        ["private", "public", "lead", "frontend", "shared"].map(zone)
    );
    assert_eq!(
        zones_of(views, "lead"),
        ["frontend", "lead", "public", "shared"]
    );
    assert_eq!(views.full_only_zone(), &zone("private"));
    assert_eq!(
        repo.repo_config
            .label_for_path(&ScopePath::parse("/web/index.ts").unwrap()),
        zone("frontend")
    );
    assert_eq!(
        repo.repo_config.history.rewrites[0].action,
        HistoryRewriteAction::RedactHistory { to: zone("shared") }
    );
    assert_eq!(
        repo.policy.rules(),
        [LabelRule {
            path: ScopePath::parse("/web/app.ts").unwrap(),
            zone: zone("frontend"),
        }]
    );

    let transition = repo.visibility_change_sets[0].views.as_ref().unwrap();
    assert_eq!(&transition.after, views);
    let agent = zones_of(&transition.before, "agent");
    assert_eq!(agent, ["agent", "public", "review"]);
    assert_eq!(zones_of(&transition.before, "review"), agent);
    assert!(transition.before.may_read_view(
        &ViewId::parse("agent").unwrap(),
        &ViewId::parse("public").unwrap()
    ));
    assert_eq!(
        BTreeSet::from_iter(transition.before.zones().iter().map(ZoneId::as_str)),
        BTreeSet::from(["agent", "private", "public", "review"])
    );

    let read_models = db
        .query_all_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT read_model.audience, read_model.root_tree_oid IS NOT NULL AS rooted,
                    read_model.views,
                    EXISTS (SELECT 1 FROM scope_projection_trees tree
                        WHERE tree.repo_id = read_model.repo_id
                          AND tree.audience = read_model.audience) AS has_trees
             FROM scope_projection_read_models read_model
             WHERE read_model.repo_id = 'zones-owner/mono'
             ORDER BY read_model.audience",
        ))
        .await
        .unwrap()
        .into_iter()
        .map(|row| {
            (
                row.try_get::<String>("", "audience").unwrap(),
                row.try_get::<bool>("", "rooted").unwrap(),
                serde_json::from_value::<Views>(row.try_get("", "views").unwrap()).unwrap()
                    == *views,
                row.try_get::<bool>("", "has_trees").unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        read_models,
        [
            ("private".to_string(), true, true, true),
            ("public".to_string(), true, true, true),
        ]
    );
}
