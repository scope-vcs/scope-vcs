use crate::db::migration_tests::migrated_store;
use scope_domain::{
    repo_config::{RepoConfig, RepoConfigFileRule},
    views::{ViewDefinition, ViewId, ViewReaders, ViewZones, Views, ZoneId},
};
use sea_orm::ConnectionTrait;

fn zone(raw: &str) -> ZoneId {
    ZoneId::parse(raw).unwrap()
}

fn repo_config() -> RepoConfig {
    let mut config = RepoConfig::with_default_zone(zone("public"));
    config.files.rules = vec![RepoConfigFileRule {
        path: "/secret/**".into(),
        zone: zone("private"),
    }]
    .into();
    config
}

#[tokio::test]
async fn an_owners_repository_list_shows_each_viewer_exactly_the_repositories_they_can_open() {
    let store = migrated_store();
    let views = |readers, zones: &[&str]| {
        Views::new(
            ["public", "docs", "private"].map(zone).to_vec(),
            vec![
                ViewDefinition {
                    id: ViewId::parse("public").unwrap(),
                    name: "Public".into(),
                    zones: ViewZones::Some(zones.iter().map(|id| zone(id)).collect()),
                    readers,
                },
                ViewDefinition {
                    id: ViewId::parse("private").unwrap(),
                    name: "Private".into(),
                    zones: ViewZones::All,
                    readers: ViewReaders::Assigned,
                },
            ],
        )
        .unwrap()
    };
    let config = |views| RepoConfig {
        views,
        ..repo_config()
    };
    let builtin = repo_config();
    let docs = config(views(ViewReaders::Anyone, &["public", "docs"]));
    let assigned = config(views(ViewReaders::Assigned, &["public", "docs"]));
    let repositories = [
        ("open", &builtin, "public", "/a", ""),
        ("deleted", &builtin, "public", "/a", "file deleted"),
        ("rules", &builtin, "public", "/.scope/a", ""),
        ("hidden", &builtin, "private", "/secret/a", ""),
        ("joined", &builtin, "private", "/secret/a", ""),
        ("waiting", &builtin, "public", "/a", "never pushed"),
        ("opened", &builtin, "private", "/a", "rules changed"),
        (
            "retracted",
            &builtin,
            "public",
            "/secret/a",
            "rules changed",
        ),
        ("docs", &docs, "docs", "/a", ""),
        ("undocumented", &builtin, "docs", "/a", ""),
        ("assigned", &assigned, "public", "/a", ""),
    ];
    store
        .db
        .execute_unprepared(
            "INSERT INTO scope_users (id, handle, email, email_verified) VALUES
                ('owner', 'owner', 'owner@example.test', TRUE),
                ('member', 'member', 'member@example.test', TRUE),
                ('stranger', 'stranger', 'stranger@example.test', TRUE);",
        )
        .await
        .unwrap();
    for (name, config, zone_id, path, condition) in repositories {
        let deleted = condition == "file deleted";
        let state = match condition {
            "never pushed" => "AwaitingFirstPush",
            _ => "Ready",
        };
        let digest = match condition {
            "rules changed" => "older".to_string(),
            _ => scope_vcs::policy_digest(config),
        };
        let config = serde_json::to_string(config).unwrap();
        store
            .db
            .execute_unprepared(&format!(
                "INSERT INTO scope_repositories (
                    id, owner_handle, name, owner_user_id, publication_state, change_version,
                    content_version, repo_config, policy, incarnation_id, vcs_backend
                 ) VALUES ('owner/{name}', 'owner', '{name}', 'owner', '{state}', 5, 5, '{config}',
                    '{{}}', 'repoi_{name}', 'native');
                 INSERT INTO scope_vcs_path_versions
                    (repo_id, zone_id, path, zone_seq, mode, object_id, size_bytes, deleted, is_latest)
                 SELECT 'owner/{name}', '{zone_id}', '{path}', 1, file.*, {deleted}, TRUE
                 FROM (SELECT 0::smallint, repeat('0', 64), 1::bigint WHERE NOT {deleted}) AS file
                 RIGHT JOIN (SELECT 1) AS row ON TRUE;
                 INSERT INTO scope_vcs_zone_frontiers
                    (repo_id, zone_id, head_seq, policy_digest, updated_at_unix)
                 VALUES ('owner/{name}', '{zone_id}', 1, '{digest}', 1);"
            ))
            .await
            .unwrap();
    }
    store
        .db
        .execute_unprepared(
            r#"INSERT INTO scope_repository_members
                (repo_id, user_id, permissions, created_at_unix, updated_at_unix)
             VALUES ('owner/joined', 'member',
                '{"view":"private","can_push":false,"can_change_file_visibility":false}', 1, 1);"#,
        )
        .await
        .unwrap();
    let store = store.repositories();
    let shown = ["docs", "open", "opened"];
    let everything = repositories.map(|(name, ..)| name).into_iter();
    for (viewer, mut expected) in [
        (None, shown.to_vec()),
        (Some("stranger"), shown.to_vec()),
        (Some("member"), [&shown[..], &["joined"]].concat()),
        (Some("owner"), everything.collect()),
    ] {
        expected.sort_unstable();
        let listed = store
            .owner_profile("owner", viewer)
            .await
            .unwrap()
            .unwrap()
            .repositories;
        let names = listed.iter().map(|repo| repo.name.as_str());
        assert_eq!(names.collect::<Vec<_>>(), expected, "{viewer:?}");
        for name in repositories.map(|(name, ..)| name) {
            let opened = store
                .repository_read_access("owner", name, viewer)
                .await
                .unwrap();
            let summary = store.repo_summary("owner", name, viewer).await.unwrap();
            let listed = listed.iter().find(|repo| repo.name == name);
            assert_eq!(listed, summary.as_ref(), "{name} for {viewer:?}");
            assert_eq!(
                listed.map(|repo| &repo.access),
                opened.as_ref().map(|repo| &repo.access),
                "{name} for {viewer:?}"
            );
        }
    }
}
