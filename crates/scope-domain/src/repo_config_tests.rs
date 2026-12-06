use super::*;
use crate::views::ViewDefinition;
use crate::views::fixtures::{assigned, builtin_with, monorepo, view, zone};
use std::collections::BTreeSet;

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
fn custom_zone_cross_spelling_rules_only_narrow_and_fail_closed_on_conflict() {
    let views = builtin_with(
        &["public", "agent", "partner", "isolated", "private"],
        vec![
            assigned("agent", &["public", "agent"]),
            assigned("partner", &["public", "partner"]),
            assigned("isolated", &["isolated"]),
        ],
    );
    let (agent, partner, isolated) = (zone("agent"), zone("partner"), zone("isolated"));

    let mut public_default = RepoConfig::with_default_zone(ZoneId::public());
    public_default.views = views.clone();
    public_default.files.rules = [
        ("/internal/**", agent.clone()),
        ("/isolated/**", isolated.clone()),
        ("/shared/**", agent.clone()),
        ("/SHARED/**", partner.clone()),
        ("/nested/**", agent.clone()),
        ("/NESTED/sub/**", ZoneId::private()),
        ("/NESTED/sub/open/**", agent.clone()),
    ]
    .into_iter()
    .map(|(path, zone)| RepoConfigFileRule {
        path: path.to_string(),
        zone,
    })
    .collect();
    public_default.validate().unwrap();

    for (path, expected) in [
        ("/Internal/a.txt", agent.clone()),
        ("/Isolated/a.txt", ZoneId::private()),
        ("/isolated/a.txt", isolated),
        ("/Shared/a.txt", ZoneId::private()),
        ("/shared/a.txt", agent.clone()),
        ("/SHARED/a.txt", partner),
        ("/nested/sub/open/a.txt", ZoneId::private()),
        ("/NESTED/sub/open/a.txt", agent.clone()),
    ] {
        assert_eq!(
            public_default.label_for_path(&ScopePath::parse(path).unwrap()),
            expected,
            "{path}"
        );
    }

    let mut private_default = RepoConfig::with_default_zone(ZoneId::private());
    private_default.views = views;
    private_default.files.rules = vec![RepoConfigFileRule {
        path: "/Secret.txt".to_string(),
        zone: agent.clone(),
    }];
    private_default.validate().unwrap();
    assert_eq!(
        private_default.label_for_path(&ScopePath::parse("/Secret.txt").unwrap()),
        agent
    );
    assert_eq!(
        private_default.label_for_path(&ScopePath::parse("/secret.txt").unwrap()),
        ZoneId::private()
    );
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
fn scope_control_rules_and_rewrites_are_rejected() {
    for (path, visibility) in [
        ("/.scope/**", "public"),
        ("/.scope/runs/test.yml", "private"),
        ("/.scope/RULES.md", "private"),
    ] {
        let mut json =
            serde_json::to_value(RepoConfig::with_default_zone(ZoneId::private())).unwrap();
        json["files"]["rules"] = serde_json::json!([{ "path": path, "zone": visibility }]);
        let json = serde_json::to_string(&json).unwrap();
        let error = RepoConfig::parse_json(json.as_bytes()).unwrap_err();
        assert!(matches!(error, RepoConfigError::ReservedControlPath(_)));
    }
    let error = RepoConfig::parse_json(
        br#"{
            "kind":"scope.repo-config","version":5,"zones":["public","private"],"views":[{"id":"public","name":"Public","zones":["public"],"readers":"anyone"},{"id":"private","name":"Private","zones":"all","readers":"assigned"}],
            "files":{"default":"private","rules":[]},
            "history":{"rewrites":[{"path":"/.scope/RULES.md","action":{"kind":"redact-history","to":"private"}}]}
        }"#,
    )
    .unwrap_err();
    assert!(matches!(error, RepoConfigError::ReservedControlPath(_)));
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
fn history_rewrites_are_accepted_for_supported_actions() {
    let config = RepoConfig::parse_json(
        br#"{
            "kind": "scope.repo-config",
            "version": 5,
            "zones":["public","private"],
            "views":[{"id":"public","name":"Public","zones":["public"],"readers":"anyone"},{"id":"private","name":"Private","zones":"all","readers":"assigned"}],
            "files": {
                "default": "private",
                "rules": []
            },
            "history": {
                "rewrites": [
                    {
                        "path": "/secret.md",
                        "action": {"kind": "redact-history", "to": "private"}
                    }
                ]
            }
        }"#,
    )
    .unwrap();

    let rewrite = &config.history.rewrites[0];
    assert_eq!(
        rewrite.action,
        HistoryRewriteAction::RedactHistory {
            to: ZoneId::private()
        }
    );
    assert!(rewrite.matches_path(&ScopePath::parse("/secret.md").unwrap()));
    assert!(!rewrite.matches_path(&ScopePath::parse("/public.md").unwrap()));
}

#[test]
fn object_generations_follow_view_zones_and_history_rewrites() {
    let mut base = RepoConfig::with_default_zone(ZoneId::private());
    base.views = monorepo();
    let probes = [
        "public",
        "frontend-agent",
        "backend-agent",
        "partner-a",
        "partner-b",
        "private",
    ]
    .map(view);
    let generations = |config: &RepoConfig| {
        probes
            .clone()
            .map(|view| config.object_generation_for_view(&view))
    };
    let [public, frontend, backend, partner_a, partner_b, private] = generations(&base);
    assert_eq!(partner_a, partner_b);
    assert_eq!(
        BTreeSet::from([&public, &frontend, &backend, &partner_a, &private]).len(),
        5
    );

    let with_views = |definitions: Vec<ViewDefinition>| {
        let mut config = base.clone();
        config.views = Views::new(base.views.zones().to_vec(), definitions).unwrap();
        config
    };
    let renamed = with_views(
        base.views
            .iter()
            .cloned()
            .map(|mut definition| {
                definition.name.push('!');
                definition
            })
            .collect(),
    );
    assert_eq!(generations(&renamed), generations(&base));

    let extended = with_views(
        base.views
            .iter()
            .cloned()
            .chain([assigned("ops", &["mobile", "partner"])])
            .collect(),
    );
    let [.., extended_private] = generations(&extended);
    assert_eq!(
        generations(&extended)[..5],
        generations(&base)[..5],
        "an unrelated sibling view leaves other assigned views unchanged"
    );
    assert_ne!(extended_private, private);

    let without_public_view = with_views(
        base.views
            .iter()
            .filter(|definition| definition.id != view("public"))
            .cloned()
            .collect(),
    );
    assert!(
        without_public_view
            .views
            .zones()
            .contains(&ZoneId::public())
    );
    assert_ne!(
        without_public_view.object_generation_for_view(&ViewId::private()),
        private,
        "removing a readable view rotates the full view even when its zone stays"
    );

    let mut lone = RepoConfig::with_default_zone(zone("vault"));
    lone.views = Views::new(
        vec![zone("vault")],
        vec![Views::builtin().get(&ViewId::private()).unwrap().clone()],
    )
    .unwrap();
    let mut mirror = lone.clone();
    mirror.views = builtin_with(
        &["public", "vault", "private"],
        vec![assigned("mirror", &["vault"])],
    );
    assert_ne!(
        lone.object_generation_for_view(&ViewId::private()),
        mirror.object_generation_for_view(&view("mirror"))
    );

    let mut redacted = base;
    redacted.history.rewrites.push(HistoryRewriteRequest {
        path: "/secret.md".into(),
        action: HistoryRewriteAction::RedactHistory {
            to: ZoneId::public(),
        },
    });
    let [
        redacted_public,
        redacted_frontend,
        _,
        redacted_partner,
        _,
        redacted_private,
    ] = generations(&redacted);
    assert_ne!(redacted_public, public);
    assert_ne!(redacted_frontend, frontend);
    assert_ne!(redacted_partner, partner_a);
    assert_eq!(redacted_private, private);
}

#[test]
fn configs_reject_unknown_zones_and_views_without_a_full_only_zone() {
    let config = || {
        let mut config = RepoConfig::with_default_zone(ZoneId::private());
        config.views = monorepo();
        config
    };
    let missing = zone("missing");
    let unknown_default = RepoConfig::with_default_zone(missing.clone());
    let mut unknown_rule = config();
    unknown_rule.files.rules.push(RepoConfigFileRule {
        path: "/src/**".into(),
        zone: missing.clone(),
    });
    let mut unknown_rewrite = config();
    unknown_rewrite
        .history
        .rewrites
        .push(HistoryRewriteRequest {
            path: "/secret.md".into(),
            action: HistoryRewriteAction::RedactHistory {
                to: missing.clone(),
            },
        });
    for invalid in [unknown_default, unknown_rule, unknown_rewrite] {
        assert!(matches!(
            invalid.validate(),
            Err(RepoConfigError::UnknownZone(zone)) if zone == missing
        ));
    }
    assert!(config().validate().is_ok());

    let text = serde_json::to_string(&config()).unwrap();
    assert!(
        ["kind", "version", "zones", "views", "files", "history"]
            .map(|key| text.find(&format!("\"{key}\"")).unwrap())
            .is_sorted(),
        "{text}"
    );
    let mut json = serde_json::to_value(config()).unwrap();
    json["views"][2]["zones"] = serde_json::json!(["public", "missing"]);
    assert!(matches!(
        RepoConfig::parse_json(&serde_json::to_vec(&json).unwrap()),
        Err(RepoConfigError::InvalidJson(_))
    ));
    json["views"][2]["zones"] = json["zones"].clone();
    let error = RepoConfig::parse_json(&serde_json::to_vec(&json).unwrap()).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("at least one zone must be readable only by the full view"),
        "{error}"
    );
}

#[test]
fn redaction_keeps_a_zone_moves_to_a_narrower_target_or_falls_back_to_the_full_only_zone() {
    let views = monorepo();
    for (from, to, expected) in [
        ("ui-kit", "shared", "ui-kit"),
        ("shared", "ui-kit", "ui-kit"),
        ("frontend", "backend", "private"),
        ("partner", "public", "partner"),
        ("public", "partner", "partner"),
        ("public", "missing", "private"),
    ] {
        let action = HistoryRewriteAction::RedactHistory { to: zone(to) };
        assert_eq!(
            action.redacted_zone(&views, &views, &zone(from)),
            zone(expected),
            "{from} redacted to {to}"
        );
    }
}

#[test]
fn dependency_roots_are_optional_validated_and_matched_against_repository_paths() {
    let views_json = serde_json::to_string(&Views::builtin()).unwrap();
    let views_json = &views_json[1..views_json.len() - 1];
    let config_with = |roots: &str| {
        format!(
            r#"{{"kind":"scope.repo-config","version":5,{views_json},"files":{{"default":"public"}}{roots}}}"#
        )
    };
    let legacy = RepoConfig::parse_json(config_with("").as_bytes()).unwrap();
    assert!(legacy.dependencies.is_empty());
    assert!(
        serde_json::to_value(&legacy)
            .unwrap()
            .get("dependencies")
            .is_none()
    );
    assert!(!legacy.matches_configured_root("tools/run.ts"));

    let config = RepoConfig::parse_json(
        config_with(r#","dependencies":{"roots":["/tools/**","/bin/cli.ts"]}"#).as_bytes(),
    )
    .unwrap();
    assert_eq!(
        config.configured_root_pattern("tools/nested/run.ts"),
        Some("/tools/**")
    );
    assert!(config.matches_configured_root("bin/cli.ts"));
    assert!(!config.matches_configured_root("bin/other.ts"));
    assert!(!config.matches_configured_root("toolsmith/run.ts"));
    let round_trip = RepoConfig::parse_json(&serde_json::to_vec(&config).unwrap()).unwrap();
    assert_eq!(round_trip, config);

    for (roots, relative) in [
        (r#"["tools/**"]"#, true),
        (r#"["/tools//**"]"#, false),
        (r#"["/.scope/**"]"#, false),
    ] {
        let json = config_with(&format!(r#","dependencies":{{"roots":{roots}}}"#));
        let error = RepoConfig::parse_json(json.as_bytes()).unwrap_err();
        let rejected_as_relative = matches!(error, RepoConfigError::RelativePath);
        let rejected_as_invalid = matches!(
            error,
            RepoConfigError::InvalidSegment | RepoConfigError::ReservedControlPath(_)
        );
        assert!(
            rejected_as_relative == relative && rejected_as_invalid != relative,
            "{roots} rejected with {error:?}"
        );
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
