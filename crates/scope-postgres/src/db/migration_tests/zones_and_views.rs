use super::*;
use crate::db::entities;
use scope_domain::{
    policy::{LabelRule, ScopePath},
    repo_config::HistoryRewriteAction,
    views::{ViewId, Views, ZoneId},
};
use sea_orm::EntityTrait;

#[tokio::test]
async fn v4_repositories_upgrade_into_zoned_views() {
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
    migrate_through_native_gate(&db).await;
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
}
