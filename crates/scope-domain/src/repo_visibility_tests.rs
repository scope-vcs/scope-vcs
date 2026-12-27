use super::*;
use crate::repo_config::fixtures::{file_rules, with_rules, with_views};
use crate::views::fixtures::{assigned, builtin_with, zone};

type Rules<'a> = &'a [(&'a str, &'a str)];

fn label(config: &RepoConfig, path: &str) -> ZoneId {
    config.label_for_path(&ScopePath::parse(path).unwrap())
}

fn directory<'a>(path: &'a str, file_paths_under: Vec<&'a str>) -> VisibilityTarget<'a> {
    VisibilityTarget {
        name: path.rsplit('/').next().unwrap_or(path),
        path,
        kind: VisibilityNodeKind::Directory,
        reserved: false,
        file_paths_under,
    }
}

fn file(path: &str) -> VisibilityTarget<'_> {
    VisibilityTarget {
        name: path.rsplit('/').next().unwrap_or(path),
        path,
        kind: VisibilityNodeKind::File,
        reserved: false,
        file_paths_under: vec![path],
    }
}

#[test]
fn folder_toggle_canonicalizes_subtree_rules() {
    let cases: [(Rules, _, Rules); 6] = [
        (
            &[("/src/private.clone()/**", "public")],
            vec!["/src/lib.rs", "/src/private.clone()/key"],
            &[("/src/**", "public")],
        ),
        (
            &[("/src/lib.rs", "public")],
            vec!["/src/lib.rs", "/src/secret.rs"],
            &[("/src/**", "public")],
        ),
        (
            &[("/src/a.rs", "public"), ("/src/b.rs", "public")],
            vec!["/src/a.rs", "/src/b.rs"],
            &[],
        ),
        (
            &[("/src/lib.rs", "public"), ("/src/secrets/**", "private")],
            vec!["/src/lib.rs", "/src/secrets/key"],
            &[("/src/**", "public"), ("/src/secrets/**", "private")],
        ),
        (
            &[("/src/**", "public"), ("/src/secrets/**", "private")],
            vec!["/src/lib.rs", "/src/secrets/key"],
            &[],
        ),
        (
            &[
                ("/Docs/key", "private"),
                ("/docs/**", "private"),
                ("/src/lib.rs", "public"),
            ],
            vec!["/src/lib.rs", "/src/secret.rs"],
            &[("/src/**", "public")],
        ),
    ];
    for (rules, paths, expected) in cases {
        let mut config = with_rules("private", rules);
        assert!(toggle_visibility_target(&mut config, directory("/src", paths)).changed);
        assert_eq!(config.files.rules, file_rules(expected));
    }
}

#[test]
fn reserved_scope_paths_cannot_be_toggled_public() {
    let mut config = with_rules("public", &[]);
    let target = VisibilityTarget {
        name: "test.yml",
        path: "/.scope/runs/test.yml",
        kind: VisibilityNodeKind::File,
        reserved: true,
        file_paths_under: vec!["/.scope/runs/test.yml"],
    };

    let result = toggle_visibility_target(&mut config, target.clone());

    assert!(!result.changed);
    assert!(config.files.rules.is_empty());
    assert_eq!(
        target_visibility(&config, &target),
        ReviewLabel::Zone(ZoneId::private())
    );
}

#[test]
fn toggling_one_spelling_does_not_expose_another_spelling() {
    let mut private_default = with_rules("private", &[]);
    assert!(toggle_visibility_target(&mut private_default, file("/Secret.txt")).changed);
    assert_eq!(label(&private_default, "/Secret.txt"), ZoneId::public());
    assert_eq!(label(&private_default, "/secret.txt"), ZoneId::private());
    assert_eq!(
        rule_label(&private_default, &file("/secret.txt")),
        "inherited default"
    );

    let agent = zone("agent");
    let mut custom_config = with_views(
        builtin_with(
            &["public", "private", "agent"],
            vec![assigned("agent", &["public", "agent"])],
        ),
        "private",
        &[],
    );
    assert!(toggle_visibility_target(&mut custom_config, file("/Secret.txt")).changed);
    assert_eq!(label(&custom_config, "/Secret.txt"), agent);
    assert_eq!(label(&custom_config, "/secret.txt"), ZoneId::private());
    assert_eq!(
        rule_label(&custom_config, &file("/secret.txt")),
        "inherited default"
    );

    let mut public_default = with_rules("public", &[("/secrets/key.txt", "private")]);
    assert_eq!(
        label(&public_default, "/Secrets/Key.txt"),
        ZoneId::private()
    );
    assert_eq!(
        rule_label(&public_default, &file("/Secrets/Key.txt")),
        "inherited /secrets/key.txt"
    );
    assert!(toggle_visibility_target(&mut public_default, file("/Secrets/Key.txt")).changed);
    assert_eq!(label(&public_default, "/Secrets/Key.txt"), ZoneId::public());
    assert_eq!(
        label(&public_default, "/secrets/key.txt"),
        ZoneId::private()
    );
    assert_eq!(
        label(&public_default, "/SECRETS/KEY.TXT"),
        ZoneId::private()
    );

    let conflict_then_private = with_views(
        builtin_with(
            &["public", "team-a", "team-b", "private"],
            vec![
                assigned("team-a", &["public", "team-a"]),
                assigned("team-b", &["public", "team-b"]),
            ],
        ),
        "public",
        &[
            ("/secrets/**", "team-a"),
            ("/Secrets/**", "team-b"),
            ("/SECRETS/**", "private"),
        ],
    );
    assert_eq!(
        label(&conflict_then_private, "/sEcReTs/key.txt"),
        ZoneId::private()
    );
    assert_eq!(
        rule_label(&conflict_then_private, &file("/sEcReTs/key.txt")),
        "inherited /SECRETS/**"
    );
}

#[test]
fn an_unrelated_edit_or_rule_order_never_changes_another_paths_label() {
    let cases: [(&str, Rules); 4] = [
        (
            "private",
            &[("/secrets/**", "public"), ("/SECRETS/**", "private")],
        ),
        (
            "public",
            &[
                ("/a/**", "private"),
                ("/A/**", "public"),
                ("/A/b/**", "public"),
            ],
        ),
        (
            "public",
            &[
                ("/a/**", "public"),
                ("/A/**", "private"),
                ("/A/b/**", "private"),
            ],
        ),
        (
            "public",
            &[
                ("/docs/**", "public"),
                ("/DOCS/**", "private"),
                ("/docs/guide.md", "private"),
            ],
        ),
    ];
    let probes = [
        "/secrets/key.txt",
        "/SECRETS/key.txt",
        "/Secrets/key.txt",
        "/a/b/x",
        "/A/b/x",
        "/a/B/x",
        "/A/B/x",
        "/docs",
        "/Docs",
        "/docs/guide.md",
        "/Docs/guide.md",
    ];
    let labels = |config: &RepoConfig| {
        probes
            .iter()
            .map(|path| (*path, label(config, path)))
            .collect::<Vec<_>>()
    };
    for (default, rules) in cases {
        let original = with_rules(default, rules);
        let reversed = with_rules(default, &rules.iter().copied().rev().collect::<Vec<_>>());
        let expected = labels(&original);
        assert_eq!(labels(&reversed), expected, "{:?}", original.files.rules);

        for mut edited in [original, reversed] {
            let unrelated = "/unrelated.txt";
            let before = label(&edited, unrelated);
            assert!(toggle_visibility_target(&mut edited, file(unrelated)).changed);
            assert_ne!(label(&edited, unrelated), before);
            assert_eq!(labels(&edited), expected, "{:?}", edited.files.rules);
        }
    }
}
