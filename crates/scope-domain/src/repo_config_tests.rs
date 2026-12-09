use super::*;
use crate::views::fixtures::{view, zone};

#[test]
fn version_one_config_is_rejected() {
    let mut json = serde_json::to_value(RepoConfig::with_default_zone(ZoneId::private())).unwrap();
    json["version"] = serde_json::json!(1);
    assert!(matches!(
        RepoConfig::parse_json(&serde_json::to_vec(&json).unwrap()),
        Err(RepoConfigError::InvalidVersion)
    ));
}

#[test]
fn config_default_and_rules_determine_visibility() {
    let config = RepoConfig::parse_json(
        br#"{
            "kind": "scope.repo-config",
            "version": 5,
            "zones":["public","private"],
            "views":[{"id":"public","name":"Public","zones":["public"],"readers":"anyone"},{"id":"private","name":"Private","zones":"all","readers":"assigned"}],
            "files": {
                "default": "private",
                "rules": [
                    { "path": "/README.md", "zone": "public" },
                    { "path": "/src/**", "zone": "public" },
                    { "path": "/src/secrets/**", "zone": "private" }
                ]
            }
        }"#,
    )
    .unwrap();

    for (path, expected) in [
        ("/README.md", ZoneId::public()),
        ("/src/lib.rs", ZoneId::public()),
        ("/src/secrets/key.txt", ZoneId::private()),
        ("/notes.txt", ZoneId::private()),
    ] {
        assert_eq!(
            config.label_for_path(&ScopePath::parse(path).unwrap()),
            expected
        );
    }
}

#[test]
fn restrictive_rules_match_across_case_and_unicode_while_public_rules_stay_exact() {
    let mut config = RepoConfig::with_default_zone(ZoneId::public());
    config.files.rules = [
        ("/secrets/**", ZoneId::private()),
        ("/Docs/Caf\u{e9}.md", ZoneId::private()),
        ("/STRASSE", ZoneId::private()),
        (
            "/\u{03c3}\u{03c4}\u{03b9}\u{03b3}\u{03bc}\u{03b1}\u{03c2}",
            ZoneId::private(),
        ),
        ("/ma\u{0131}n.txt", ZoneId::private()),
        ("/\u{0130}stanbul", ZoneId::private()),
        ("/secrets/public.txt", ZoneId::public()),
    ]
    .into_iter()
    .map(|(path, zone)| RepoConfigFileRule {
        path: path.to_string(),
        zone,
    })
    .collect();
    config.history.rewrites = vec![HistoryRewriteRequest {
        path: "/Secrets/**".to_string(),
        action: HistoryRewriteAction::RedactHistory {
            to: ZoneId::private(),
        },
    }];
    config.validate().unwrap();

    for (path, expected) in [
        ("/Secrets/key.txt", ZoneId::private()),
        ("/SECRETS", ZoneId::private()),
        ("/secrets/Nested/KEY", ZoneId::private()),
        ("/docs/cafe\u{301}.md", ZoneId::private()),
        ("/DOCS/CAF\u{c9}.MD", ZoneId::private()),
        ("/stra\u{df}e", ZoneId::private()),
        ("/STRA\u{1e9e}E", ZoneId::private()),
        (
            "/\u{03c3}\u{03c4}\u{03b9}\u{03b3}\u{03bc}\u{03b1}\u{03c3}",
            ZoneId::private(),
        ),
        ("/ma\u{0131}n.txt", ZoneId::private()),
        ("/main.txt", ZoneId::public()),
        ("/MAIN.TXT", ZoneId::public()),
        ("/i\u{0307}stanbul", ZoneId::private()),
        ("/istanbul", ZoneId::public()),
        ("/secrets/public.txt", ZoneId::public()),
        ("/Secrets/public.txt", ZoneId::private()),
        ("/secrets2/key.txt", ZoneId::public()),
        ("/docs/cafe.md", ZoneId::public()),
    ] {
        assert_eq!(
            config.label_for_path(&ScopePath::parse(path).unwrap()),
            expected,
            "{path}"
        );
    }

    let mut private_default = RepoConfig::with_default_zone(ZoneId::private());
    private_default.files.rules = [
        ("/docs/**", ZoneId::public()),
        ("/ma\u{0131}n.txt", ZoneId::public()),
        ("/Caf\u{e9}/a.txt", ZoneId::public()),
        ("/cafe\u{301}/a.txt", ZoneId::private()),
    ]
    .into_iter()
    .map(|(path, zone)| RepoConfigFileRule {
        path: path.to_string(),
        zone,
    })
    .collect();
    private_default.validate().unwrap();
    for (path, expected) in [
        ("/docs/guide.md", ZoneId::public()),
        ("/Docs/guide.md", ZoneId::private()),
        ("/ma\u{0131}n.txt", ZoneId::public()),
        ("/main.txt", ZoneId::private()),
        ("/Caf\u{e9}/a.txt", ZoneId::public()),
        ("/cafe\u{301}/a.txt", ZoneId::private()),
        ("/CAF\u{c9}/A.TXT", ZoneId::private()),
    ] {
        assert_eq!(
            private_default.label_for_path(&ScopePath::parse(path).unwrap()),
            expected,
            "{path}"
        );
    }

    let rewrite = &config.history.rewrites[0];
    assert!(rewrite.matches_path(&ScopePath::parse("/secrets/key.txt").unwrap()));
    assert!(!rewrite.matches_path(&ScopePath::parse("/secrets2/key.txt").unwrap()));
}

#[test]
fn scope_controls_are_private_except_for_canonical_rules() {
    let config = RepoConfig::parse_json(
        br#"{
            "kind": "scope.repo-config",
            "version": 5,
            "zones":["public","private"],
            "views":[{"id":"public","name":"Public","zones":["public"],"readers":"anyone"},{"id":"private","name":"Private","zones":"all","readers":"assigned"}],
            "files": {
                "default": "public",
                "rules": []
            }
        }"#,
    )
    .unwrap();

    for path in ["/.scope/repo.json", "/.scope/runs/test.yml", "/.scope"] {
        assert_eq!(
            config.label_for_path(&ScopePath::parse(path).unwrap()),
            ZoneId::private()
        );
    }
    assert_eq!(
        config.label_for_path(&ScopePath::parse("/.scope/RULES.md").unwrap()),
        ZoneId::public()
    );

    let mut private_config = RepoConfig::with_default_zone(ZoneId::private());
    private_config.files.rules.push(RepoConfigFileRule {
        path: "/.scope/RULES.md".to_string(),
        zone: ZoneId::private(),
    });
    assert_eq!(
        private_config.label_for_path(&ScopePath::parse("/.scope/RULES.md").unwrap()),
        ZoneId::public()
    );
    private_config.views = Views::new(
        vec![ZoneId::private()],
        vec![Views::builtin().get(&ViewId::private()).unwrap().clone()],
    )
    .unwrap();
    assert_eq!(
        private_config.label_for_path(&ScopePath::parse("/.scope/RULES.md").unwrap()),
        ZoneId::private()
    );
}

#[test]
fn non_canonical_paths_are_rejected_in_rules_and_rewrites() {
    for path in ["/secrets//**", "/secrets/** ", "/README.md "] {
        for section in [
            format!(r#""rules":[{{"path":"{path}","zone":"private"}}]"#),
            format!(
                r#""rules":[]}},"history":{{"rewrites":[{{"path":"{path}","action":{{"kind":"redact-history","to":"private"}}}}]"#
            ),
        ] {
            let views_json = serde_json::to_string(&Views::builtin()).unwrap();
            let views_json = &views_json[1..views_json.len() - 1];
            let json = format!(
                r#"{{"kind":"scope.repo-config","version":5,{views_json},"files":{{"default":"public",{section}}}}}"#
            );
            let error = RepoConfig::parse_json(json.as_bytes()).unwrap_err();
            assert!(
                matches!(
                    error,
                    RepoConfigError::InvalidSegment | RepoConfigError::RelativePath
                ),
                "{path} should be rejected, got {error:?}"
            );
        }
    }
}

#[test]
fn view_hides_descendant_catches_hidden_recursive_rules_covering_a_visible_path() {
    let mut config = RepoConfig::with_default_zone(zone("public"));
    config.files.rules = vec![
        RepoConfigFileRule {
            path: "/docs/**".into(),
            zone: zone("private"),
        },
        RepoConfigFileRule {
            path: "/docs".into(),
            zone: zone("public"),
        },
        RepoConfigFileRule {
            path: "/parent/**".into(),
            zone: zone("private"),
        },
        RepoConfigFileRule {
            path: "/parent/exact".into(),
            zone: zone("public"),
        },
        RepoConfigFileRule {
            path: "/parent/open/**".into(),
            zone: zone("public"),
        },
    ];
    let public = view("public");
    let docs = ScopePath::parse("/docs").unwrap();
    let parent_exact = ScopePath::parse("/parent/exact").unwrap();
    let parent_open = ScopePath::parse("/parent/open/file").unwrap();
    assert_eq!(config.label_for_path(&docs), zone("public"));
    assert!(config.view_hides_descendant(&public, &docs));
    assert_eq!(config.label_for_path(&parent_exact), zone("public"));
    assert!(config.view_hides_descendant(&public, &parent_exact));
    assert_eq!(config.label_for_path(&parent_open), zone("public"));
    assert!(!config.view_hides_descendant(&public, &parent_open));
}

#[test]
fn history_redacted_zone_applies_matching_rewrites_with_caseless_unicode_matching() {
    let mut config = RepoConfig::with_default_zone(zone("public"));
    config.history.rewrites = vec![HistoryRewriteRequest {
        path: "/Caf\u{00e9}/secret.txt".into(),
        action: HistoryRewriteAction::RedactHistory {
            to: zone("private"),
        },
    }];
    let nfd = ScopePath::parse("/Cafe\u{0301}/secret.txt").unwrap();
    let other = ScopePath::parse("/Caf\u{00e9}/public.txt").unwrap();
    assert_eq!(
        config.history_redacted_zone(&nfd, &zone("public")),
        zone("private")
    );
    assert_eq!(
        config.history_redacted_zone(&other, &zone("public")),
        zone("public")
    );
}
