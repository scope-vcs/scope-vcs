use crate::support::{
    assigned_view, builtin_views_with, private, private_rule, private_zone, public, public_rule,
    public_zone, zone,
};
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

    let mut config = RepoConfig::with_default_zone(private_zone());
    config.files.rules.push(RepoConfigFileRule {
        path: "/public.txt".to_string(),
        zone: public_zone(),
    });
    config.validate().unwrap();
    assert_eq!(config.label_for_path(&path("/public.txt")), public_zone());
    for value in [
        "/public.txt ",
        "/public.txt\t",
        "/public.txt\n",
        "/.scope/RULES.md ",
    ] {
        assert_eq!(
            config.label_for_path(&path(value)),
            private_zone(),
            "{value:?}"
        );
    }
    assert_eq!(
        config.label_for_path(&path("/.scope/RULES.md")),
        public_zone()
    );
}

fn policy_with_private_internal() -> Policy {
    let mut policy = Policy::new(public_zone());
    policy
        .add_rule(private_rule(path("/internal")), &Views::builtin())
        .unwrap();
    policy
}

#[test]
fn private_parent_hides_children() {
    let policy = policy_with_private_internal();
    let path = path("/internal/model.rs");

    assert!(!policy.can_read(&path, &public(), &Views::builtin()));
    assert!(policy.can_read(&path, &private(), &Views::builtin()));
}

#[test]
fn batched_rules_preserve_visibility_and_last_replacement() {
    let rules = [
        public_rule(path("/docs")),
        private_rule(path("/docs/secrets")),
        public_rule(path("/src/lib.rs")),
        private_rule(path("/src/lib.rs")),
        public_rule(path("/src/main.rs")),
    ];
    let mut sequential = Policy::new(private_zone());
    for rule in rules.clone() {
        sequential.add_rule(rule, &Views::builtin()).unwrap();
    }
    let mut batch = Policy::new(private_zone());
    batch.add_rules(rules, &Views::builtin()).unwrap();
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
        public_zone()
    );
}

#[test]
fn batch_rejects_private_ancestors_in_either_input_order_without_mutation() {
    for parent in ["/", "/docs", "/docs/private"] {
        let rules = [
            public_rule(path("/docs/private/file")),
            private_rule(path(parent)),
        ];
        for rules in [rules.clone(), [rules[1].clone(), rules[0].clone()]] {
            let mut policy = Policy::new(public_zone());
            let error = policy.add_rules(rules, &Views::builtin()).unwrap_err();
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
    use scope_domain::policy::LabelRule;
    let views = builtin_views_with(
        &[
            "public", "shared", "ui-kit", "frontend", "backend", "private",
        ],
        vec![
            assigned_view(
                "frontend-agent",
                "Frontend",
                &["public", "shared", "ui-kit", "frontend"],
            ),
            assigned_view("backend-agent", "Backend", &["public", "shared", "backend"]),
        ],
    );
    for (parent, child, allowed) in [
        ("ui-kit", "shared", false),
        ("shared", "ui-kit", true),
        ("frontend", "backend", false),
        ("shared", "public", false),
        ("public", "shared", true),
        ("backend", "private", true),
    ] {
        let rule = |file: &str, id: &str| LabelRule {
            path: path(file),
            zone: zone(id),
        };
        let result = Policy::new(private_zone())
            .add_rules([rule("/docs", parent), rule("/docs/file", child)], &views);
        assert_eq!(result.is_ok(), allowed, "{child} under {parent}");
    }
}

#[test]
fn ancestor_lookup_respects_segment_boundaries_and_lexical_siblings() {
    let mut policy = Policy::new(private_zone());
    policy
        .add_rules(
            [
                private_rule(path("/a")),
                public_rule(path("/a-b")),
                public_rule(path("/ab/child")),
            ],
            &Views::builtin(),
        )
        .unwrap();
    let before = policy.rules().to_vec();
    assert!(matches!(
        policy.add_rule(public_rule(path("/a/child")), &Views::builtin()),
        Err(PolicyError::VisibilityIsland { .. })
    ));
    assert_eq!(policy.rules(), before);
}

#[test]
fn replacing_a_private_rule_with_public_keeps_existing_children_valid() {
    let mut policy = Policy::new(private_zone());
    policy
        .add_rule(private_rule(path("/docs")), &Views::builtin())
        .unwrap();
    policy
        .add_rules(
            [
                public_rule(path("/docs")),
                public_rule(path("/docs/guide.md")),
            ],
            &Views::builtin(),
        )
        .unwrap();
    assert_eq!(
        policy.label(&path("/docs/guide.md"), &Views::builtin()),
        public_zone()
    );
}

#[test]
fn split_rules_rejoin_to_the_same_policy_and_labels() {
    let views = Views::builtin();
    let mut policy = Policy::new(private_zone());
    policy
        .add_rules(
            [
                public_rule(path("/docs")),
                private_rule(path("/docs/secret.md")),
                public_rule(path("/readme.md")),
            ],
            &Views::builtin(),
        )
        .unwrap();

    let (directories, files) = policy
        .clone()
        .split_rules(|rule_path| rule_path.as_str().ends_with(".md"));

    assert_eq!(directories.rules(), &[public_rule(path("/docs"))]);
    assert_eq!(
        directories.label(&path("/docs/secret.md"), &views),
        public_zone()
    );
    assert_eq!(
        files,
        vec![
            private_rule(path("/docs/secret.md")),
            public_rule(path("/readme.md")),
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
            {"path": "/docs/private/open.md", "zone": "public"},
            {"path": "/docs/private", "zone": "private"},
            {"path": "/", "zone": "public"},
            {"path": "/docs/private-notes", "zone": "private"},
            {"path": "/docs/private/open.md", "zone": "private"},
        ],
    });
    let policy: Policy = serde_json::from_value(stored).unwrap();
    for (file, expected) in [
        ("/docs/private/open.md", private_zone()),
        ("/docs/private/deep/file.rs", private_zone()),
        ("/docs/private-notes/todo.md", private_zone()),
        ("/docs/privately.md", public_zone()),
        ("/", public_zone()),
    ] {
        assert_eq!(policy.label(&path(file), &views), expected, "{file}");
    }
}
