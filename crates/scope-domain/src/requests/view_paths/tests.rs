use super::*;
use crate::{
    repo_config::RepoConfigFileRule,
    requests::fixtures::{agent, agent_zone, views_with_agent},
    views::ZoneId,
};

fn config(default_zone: ZoneId) -> RepoConfig {
    RepoConfig::with_default_zone(default_zone)
}

fn agent_config() -> RepoConfig {
    let mut config = config(ZoneId::public());
    config.views = views_with_agent();
    config.files.rules = vec![
        RepoConfigFileRule {
            path: "/src/**".into(),
            zone: agent_zone(),
        },
        RepoConfigFileRule {
            path: "/ops/**".into(),
            zone: ZoneId::private(),
        },
    ];
    config.validate().unwrap();
    config
}

fn path(value: &str) -> ScopePath {
    ScopePath::parse(value).unwrap()
}

#[test]
fn current_view_paths_override_hidden_history_but_never_protected_paths() {
    let config = config(ZoneId::private());
    let history = PathHistory {
        visibility_changes: vec![(path("/visible.txt"), ZoneId::private(), ZoneId::public())],
        ..PathHistory::default()
    };
    let views = config.views.clone();
    let public = ViewId::public();
    let visible = BTreeSet::from(["/visible.txt".into(), "/.scope/repo.json".into()]);
    let paths = RequestViewPaths::new(&config, &views, &public, &visible, &history);
    assert_eq!(paths.ensure_editable(&path("/visible.txt")), Ok(()));
    assert_eq!(
        paths.ensure_editable(&path("/.scope/repo.json")),
        Err(RequestViewPathError::ProtectedPath)
    );
    assert_eq!(
        paths.ensure_editable(&path("/new.txt")),
        Err(RequestViewPathError::HiddenPath)
    );
}

#[test]
fn deleted_or_relabelled_hidden_paths_cannot_be_recreated_under_view_defaults() {
    let config = config(ZoneId::public());
    let history = PathHistory {
        file_change_labels: vec![(path("/old-private.txt"), ZoneId::private())],
        visibility_changes: vec![(path("/hidden.txt"), ZoneId::public(), ZoneId::private())],
        ..PathHistory::default()
    };
    let views = config.views.clone();
    let public = ViewId::public();
    let visible = BTreeSet::new();
    let paths = RequestViewPaths::new(&config, &views, &public, &visible, &history);
    for value in ["/old-private.txt", "/hidden.txt"] {
        assert_eq!(
            paths.ensure_editable(&path(value)),
            Err(RequestViewPathError::HiddenPath)
        );
    }
    assert_eq!(paths.ensure_editable(&path("/new.txt")), Ok(()));
}

#[test]
fn live_files_hidden_from_the_view_stay_hidden() {
    let config = config(ZoneId::public());
    let history = PathHistory {
        live_paths: BTreeSet::from([path("/live-private.txt")]),
        file_change_labels: vec![(path("/always-public.txt"), ZoneId::public())],
        ..PathHistory::default()
    };
    let views = config.views.clone();
    let public = ViewId::public();
    let visible = BTreeSet::new();
    let paths = RequestViewPaths::new(&config, &views, &public, &visible, &history);
    assert_eq!(
        paths.ensure_editable(&path("/live-private.txt")),
        Err(RequestViewPathError::HiddenPath)
    );
    assert_eq!(paths.ensure_editable(&path("/always-public.txt")), Ok(()));
}

#[test]
fn a_public_request_cannot_recreate_a_path_that_once_carried_a_custom_label() {
    let config = agent_config();
    let history = PathHistory {
        file_change_labels: vec![(path("/notes.txt"), agent_zone())],
        ..PathHistory::default()
    };
    let views = config.views.clone();
    let public = ViewId::public();
    let visible = BTreeSet::new();
    let paths = RequestViewPaths::new(&config, &views, &public, &visible, &history);
    assert_eq!(
        paths.ensure_editable(&path("/notes.txt")),
        Err(RequestViewPathError::HiddenPath)
    );
    assert_eq!(paths.ensure_editable(&path("/new.txt")), Ok(()));
}

#[test]
fn an_agent_request_edits_and_inspects_only_paths_the_agent_view_shows_or_may_create() {
    let config = agent_config();
    let history = PathHistory {
        live_paths: BTreeSet::from([path("/src/lib.rs"), path("/src/live-private.rs")]),
        visibility_changes: vec![(
            path("/src/relabeled-removed.rs"),
            ZoneId::private(),
            agent_zone(),
        )],
        file_change_labels: vec![
            (path("/old-public.txt"), ZoneId::public()),
            (path("/src/old-agent.rs"), agent_zone()),
            (path("/src/once-private.rs"), ZoneId::private()),
            (path("/src/live-private.rs"), ZoneId::private()),
        ],
    };
    let views = config.views.clone();
    let view = agent();
    let visible = BTreeSet::from(["/src/lib.rs".into()]);
    let paths = RequestViewPaths::new(&config, &views, &view, &visible, &history);
    for editable in [
        "/src/lib.rs",
        "/src/new.rs",
        "/src/old-agent.rs",
        "/old-public.txt",
        "/README.md",
    ] {
        assert_eq!(paths.ensure_editable(&path(editable)), Ok(()), "{editable}");
    }
    for hidden in [
        "/ops/deploy.sh",
        "/src/once-private.rs",
        "/src/live-private.rs",
        "/src/relabeled-removed.rs",
    ] {
        assert_eq!(
            paths.ensure_editable(&path(hidden)),
            Err(RequestViewPathError::HiddenPath),
            "{hidden}"
        );
    }
    let mut policy = crate::policy::Policy::new(ZoneId::private());
    policy
        .add_rule(
            crate::policy::LabelRule {
                path: path("/src/lib.rs"),
                zone: agent_zone(),
            },
            &crate::views::Views::builtin(),
        )
        .unwrap();
    let inspection_paths = [
        "/src/lib.rs",
        "/src/new.rs",
        "/src/old-agent.rs",
        "/old-public.txt",
        "/src/once-private.rs",
        "/src/live-private.rs",
        "/src/relabeled-removed.rs",
    ]
    .map(path);
    let inspection = policy.for_request_paths(&config, &history, &view, &inspection_paths);
    for (path, expected) in inspection_paths
        .iter()
        .zip([true, true, true, true, false, false, false])
    {
        assert_eq!(inspection.can_read(path, &view, &views), expected, "{path}");
    }
    assert_eq!(inspection.label(&path("/src/new.rs"), &views), agent_zone());
    assert!(!inspection.can_read(&path("/src/new.rs"), &ViewId::public(), &views));
    let removed = path("/src/removed-visible.rs");
    for labels in [
        [ZoneId::public(), agent_zone()],
        [agent_zone(), ZoneId::public()],
    ] {
        let mut reordered = history.clone();
        reordered
            .file_change_labels
            .extend(labels.into_iter().map(|label| (removed.clone(), label)));
        let inspected =
            policy.for_request_paths(&config, &reordered, &view, std::slice::from_ref(&removed));
        assert!(inspected.can_read(&removed, &view, &views));
        assert_eq!(inspected.label(&removed, &views), agent_zone());
    }
    for protected in ["/.scope/RULES.md", "/AGENTS.md", "/.claude/settings.json"] {
        assert_eq!(
            paths.ensure_editable(&path(protected)),
            Err(RequestViewPathError::ProtectedPath),
            "{protected}"
        );
    }
    assert_eq!(
        paths.rejection(&path("/ops/deploy.sh"), RequestViewPathError::HiddenPath),
        "/ops/deploy.sh is not shown by the Agent view"
    );
    assert_eq!(
        paths.rejection(&path("/AGENTS.md"), RequestViewPathError::ProtectedPath),
        "Agent requests cannot change maintainer-controlled paths: /AGENTS.md"
    );
}
