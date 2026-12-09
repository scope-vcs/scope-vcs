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
