use scope_domain::policy::{Policy, PolicyError, ScopePath, ScopePathError};
use scope_domain::views::Views;

fn path(value: &str) -> ScopePath {
    ScopePath::parse(value).unwrap()
}

#[test]
fn scope_paths_preserve_filename_whitespace_without_relaxing_absolute_paths() {
    for value in ["/ leading.txt", "/trailing.txt ", "/tab\t", "/line\n"] {
        assert_eq!(path(value).as_str(), value);
    }
    assert_eq!(
        ScopePath::parse(" /file"),
        Err(ScopePathError::RelativePath)
    );
    assert_eq!(
        ScopePath::parse("/../file"),
        Err(ScopePathError::InvalidSegment)
    );
    assert_eq!(
        ScopePath::parse("/./file"),
        Err(ScopePathError::InvalidSegment)
    );
    assert_eq!(path("//docs///file").as_str(), "/docs/file");
}

#[test]
fn filename_whitespace_does_not_inherit_another_files_visibility() {
    use scope_domain::repo_config::{RepoConfig, RepoConfigFileRule};

    let mut config = RepoConfig::with_default_view(crate::support::private());
    config.files.rules.push(RepoConfigFileRule {
        path: "/public.txt".to_string(),
        view: crate::support::public(),
    });
    config.validate().unwrap();
    assert_eq!(
        config.label_for_path(&path("/public.txt")),
        crate::support::public()
    );
    for value in [
        "/public.txt ",
        "/public.txt\t",
        "/public.txt\n",
        "/.scope/RULES.md ",
    ] {
        assert_eq!(
            config.label_for_path(&path(value)),
            crate::support::private(),
            "{value:?}"
        );
    }
    assert_eq!(
        config.label_for_path(&path("/.scope/RULES.md")),
        crate::support::public()
    );
}

fn policy_with_private_internal() -> Policy {
    let mut policy = Policy::new(crate::support::public());
    policy
        .add_rule(
            crate::support::private_rule(path("/internal")),
            &scope_domain::views::Views::builtin(),
        )
        .unwrap();
    policy
}

#[test]
fn private_parent_hides_children() {
    let policy = policy_with_private_internal();
    let path = path("/internal/model.rs");

    assert!(!policy.can_read(&path, &crate::support::public(), &Views::builtin()));
    assert!(policy.can_read(&path, &crate::support::private(), &Views::builtin()));
}

#[test]
fn batched_rules_preserve_visibility_and_last_replacement() {
    let rules = [
        crate::support::public_rule(path("/docs")),
        crate::support::private_rule(path("/docs/secrets")),
        crate::support::public_rule(path("/src/lib.rs")),
        crate::support::private_rule(path("/src/lib.rs")),
        crate::support::public_rule(path("/src/main.rs")),
    ];
    let mut sequential = Policy::new(crate::support::private());
    for rule in rules.clone() {
        sequential
            .add_rule(rule, &scope_domain::views::Views::builtin())
            .unwrap();
    }
    let mut batch = Policy::new(crate::support::private());
    batch
        .add_rules(rules, &scope_domain::views::Views::builtin())
        .unwrap();
    assert_eq!(batch.rules(), sequential.rules());
    for file in [
        "/docs/guide.md",
        "/docs/secrets/key",
        "/src/lib.rs",
        "/src/main.rs",
        "/other",
    ] {
        assert_eq!(
            batch.label(&path(file), &Views::builtin()),
            sequential.label(&path(file), &Views::builtin())
        );
    }
    batch.remove_rule(&path("/docs/secrets"));
    assert_eq!(
        batch.label(&path("/docs/secrets/key"), &Views::builtin()),
        crate::support::public()
    );
}

#[test]
fn batch_rejects_private_ancestors_in_either_input_order_without_mutation() {
    for parent in ["/", "/docs", "/docs/private"] {
        let rules = [
            crate::support::public_rule(path("/docs/private/file")),
            crate::support::private_rule(path(parent)),
        ];
        for rules in [rules.clone(), [rules[1].clone(), rules[0].clone()]] {
            let mut policy = Policy::new(crate::support::public());
            let error = policy
                .add_rules(rules, &scope_domain::views::Views::builtin())
                .unwrap_err();
            assert_eq!(
                error,
                PolicyError::VisibilityIsland {
                    child: path("/docs/private/file"),
                    parent: path(parent),
                }
            );
            assert!(policy.rules().is_empty());
        }
    }
}

#[test]
fn child_rules_cannot_reach_readers_their_labelled_parent_excludes() {
    use scope_domain::{
        policy::LabelRule,
        views::{ViewDefinition, ViewId, ViewIncludes, ViewReaders},
    };
    let id = |value: &str| ViewId::parse(value).unwrap();
    let mut definitions = Vec::<ViewDefinition>::from(Views::builtin());
    for (view, includes) in [("agent", vec!["public"]), ("ops", vec![])] {
        definitions.push(ViewDefinition {
            id: id(view),
            name: view.into(),
            includes: ViewIncludes::Some(includes.into_iter().map(id).collect()),
            readers: ViewReaders::Assigned,
        });
    }
    let views = Views::new(definitions).unwrap();
    for (parent, child, allowed) in [
        ("agent", "public", false),
        ("agent", "ops", false),
        ("public", "agent", true),
        ("agent", "private", true),
    ] {
        let mut policy = Policy::new(crate::support::private());
        let result = policy.add_rules(
            [
                LabelRule {
                    path: path("/docs"),
                    view: id(parent),
                },
                LabelRule {
                    path: path("/docs/file"),
                    view: id(child),
                },
            ],
            &views,
        );
        assert_eq!(result.is_ok(), allowed, "{child} under {parent}");
    }
}

#[test]
fn ancestor_lookup_respects_segment_boundaries_and_lexical_siblings() {
    let mut policy = Policy::new(crate::support::private());
    policy
        .add_rules(
            [
                crate::support::private_rule(path("/a")),
                crate::support::public_rule(path("/a-b")),
                crate::support::public_rule(path("/ab/child")),
            ],
            &scope_domain::views::Views::builtin(),
        )
        .unwrap();
    let before = policy.rules().to_vec();
    assert!(matches!(
        policy.add_rule(
            crate::support::public_rule(path("/a/child")),
            &scope_domain::views::Views::builtin()
        ),
        Err(PolicyError::VisibilityIsland { .. })
    ));
    assert_eq!(policy.rules(), before);
}

#[test]
fn replacing_a_private_rule_with_public_keeps_existing_children_valid() {
    let mut policy = Policy::new(crate::support::private());
    policy
        .add_rule(
            crate::support::private_rule(path("/docs")),
            &scope_domain::views::Views::builtin(),
        )
        .unwrap();
    policy
        .add_rules(
            [
                crate::support::public_rule(path("/docs")),
                crate::support::public_rule(path("/docs/guide.md")),
            ],
            &scope_domain::views::Views::builtin(),
        )
        .unwrap();
    assert_eq!(
        policy.label(&path("/docs/guide.md"), &Views::builtin()),
        crate::support::public()
    );
}

#[test]
fn split_rules_rejoin_to_the_same_policy_and_labels() {
    let views = Views::builtin();
    let mut policy = Policy::new(crate::support::private());
    policy
        .add_rules(
            [
                crate::support::public_rule(path("/docs")),
                crate::support::private_rule(path("/docs/secret.md")),
                crate::support::public_rule(path("/readme.md")),
            ],
            &scope_domain::views::Views::builtin(),
        )
        .unwrap();

    let (directories, files) = policy
        .clone()
        .split_rules(|rule_path| rule_path.as_str().ends_with(".md"));

    assert_eq!(
        directories.rules(),
        &[crate::support::public_rule(path("/docs"))]
    );
    assert_eq!(
        directories.label(&path("/docs/secret.md"), &views),
        crate::support::public()
    );
    assert_eq!(
        files,
        vec![
            crate::support::private_rule(path("/docs/secret.md")),
            crate::support::public_rule(path("/readme.md")),
        ]
    );
    assert_eq!(directories.join_rules(files.into_iter().rev()), policy);
}

#[test]
fn stored_rules_in_any_order_resolve_the_nearest_ancestor_and_last_duplicate() {
    let views = Views::builtin();
    let stored = serde_json::json!({
        "default": "public",
        "rules": [
            {"path": "/docs/private/open.md", "view": "public"},
            {"path": "/docs/private", "view": "private"},
            {"path": "/", "view": "public"},
            {"path": "/docs/private-notes", "view": "private"},
            {"path": "/docs/private/open.md", "view": "private"},
        ],
    });
    let policy: Policy = serde_json::from_value(stored).unwrap();
    for (file, expected) in [
        ("/docs/private/open.md", crate::support::private()),
        ("/docs/private/deep/file.rs", crate::support::private()),
        ("/docs/private-notes/todo.md", crate::support::private()),
        ("/docs/privately.md", crate::support::public()),
        ("/", crate::support::public()),
    ] {
        assert_eq!(policy.label(&path(file), &views), expected, "{file}");
    }
}
