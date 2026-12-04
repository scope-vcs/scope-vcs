use super::*;
use scope_domain::{policy::LabelRule, projection::Projection};

fn view(value: &str) -> ViewId {
    ViewId::parse(value).unwrap()
}

fn views_with(zones: &[&str], custom: &[(&str, &[&str])]) -> Views {
    builtin_views_with(
        zones,
        custom
            .iter()
            .map(|(id, zones)| assigned_view(id, id, zones))
            .collect(),
    )
}

fn config_with(
    default: &str,
    views: &Views,
    rules: &[(&str, &str)],
    redact: Option<(&str, &str)>,
) -> RepoConfig {
    let mut config = RepoConfig::with_default_zone(zone(default));
    config.views = views.clone();
    config.files.rules = rules
        .iter()
        .map(|(path, label)| RepoConfigFileRule {
            path: path.to_string(),
            zone: zone(label),
        })
        .collect();
    config.history.rewrites = redact
        .into_iter()
        .map(|(path, to)| HistoryRewriteRequest {
            path: path.to_string(),
            action: HistoryRewriteAction::RedactHistory { to: zone(to) },
        })
        .collect();
    config.validate().unwrap();
    config
}

fn repo_under(views: &Views, rules: &[(&str, &str)]) -> Repository {
    let mut repo = published_test_repo(private_zone());
    repo.repo_config = config_with("private", views, rules, None);
    for (rule_path, label) in rules {
        repo.policy
            .add_rule(
                LabelRule {
                    path: path(rule_path),
                    zone: zone(label),
                },
                views,
            )
            .unwrap();
    }
    repo
}

fn update(repo: &mut Repository, config: RepoConfig) {
    apply_reviewed_config_to_repo(
        repo,
        ReviewedConfigUpdateInput {
            occurred_at_unix: 1_788_700_000,
            author_id: "owner".to_string(),
            open_requests_by_view: Default::default(),
            config,
        },
    )
    .unwrap();
}

fn project(repo: &Repository, view_key: &str) -> Projection {
    project_graph(
        &repo.graph,
        &repo.visibility_change_sets,
        repo.repo_config.views(),
        &view(view_key),
    )
}

#[test]
fn config_only_rewrite_coalesces_its_visibility_baseline() {
    let mut repo = published_repo_with_public_file("initial", "/README.md", "hello");
    repo.policy
        .add_rule(private_rule(path("/README.md")), &Views::builtin())
        .unwrap();
    repo.repo_config = config(public_zone(), Some(("/README.md", private_zone())), None);

    apply_reviewed_config_to_repo(
        &mut repo,
        ReviewedConfigUpdateInput {
            occurred_at_unix: 1_788_700_000,
            author_id: "owner".to_string(),
            open_requests_by_view: Default::default(),
            config: config(public_zone(), None, Some("/README.md")),
        },
    )
    .unwrap();

    assert_eq!(repo.visibility_change_sets.len(), 1);
    assert_eq!(repo.visibility_change_sets[0].changes.len(), 1);
    assert_eq!(
        repo.visibility_change_sets[0].changes[0].path,
        path("/README.md")
    );
    assert_eq!(
        repo.visibility_change_sets[0].changes[0].old_label,
        private_zone()
    );
    assert_eq!(
        repo.visibility_change_sets[0].changes[0].new_label,
        public_zone()
    );
}

#[test]
fn push_rewrite_coalesces_its_visibility_baseline() {
    let mut repo = published_repo_with_public_file("initial", "/README.md", "hello");
    let previous_config = config(public_zone(), Some(("/README.md", private_zone())), None);
    repo.policy
        .add_rule(private_rule(path("/README.md")), &Views::builtin())
        .unwrap();
    repo.repo_config = previous_config.clone();

    let mut update = reviewed_update(
        "2222222222222222222222222222222222222222",
        "redact and reveal",
        vec![reviewed_change("/.scope/runs/test.yml", Some("name: Test"))],
        Some(previous_config),
        config(public_zone(), None, Some("/README.md")),
    );
    update.occurred_at_unix = Some(1_788_700_000);
    apply_reviewed_update_to_repo(&mut repo, update).unwrap();

    assert_eq!(repo.visibility_change_sets.len(), 1);
    assert_eq!(
        repo.visibility_change_sets[0].occurred_at_unix,
        Some(1_788_700_000)
    );
    assert_eq!(repo.visibility_change_sets[0].changes.len(), 1);
    assert_eq!(
        repo.visibility_change_sets[0].changes[0].path,
        path("/README.md")
    );
    assert!(repo.visibility_change_sets[0].source_update_id.is_some());
}

#[test]
fn destructive_rewrite_rebuilds_each_public_boundary_safely() {
    for (name, next_content, stays_public, expected_commit) in [
        (
            "changed",
            Some(Some("sanitized")),
            true,
            Some("rv_push_2222222222222222222222222222222222222222"),
        ),
        (
            "unchanged",
            None,
            true,
            Some("rv_push_2222222222222222222222222222222222222222"),
        ),
        ("private", None, false, None),
        ("deleted", Some(None), false, None),
    ] {
        let path = "/leaked.txt";
        let mut repo = published_repo_with_public_file("leaked", path, "secret");
        let mut changes = vec![reviewed_change("/.scope/runs/test.yml", Some("name: Test"))];
        if let Some(content) = next_content {
            changes.insert(0, reviewed_change(path, content));
        }
        apply_update(
            &mut repo,
            name,
            changes,
            None,
            config(
                private_zone(),
                stays_public.then_some((path, public_zone())),
                Some(path),
            ),
        );

        let projection = project_repo(&repo, public());
        assert_eq!(
            projection
                .commits
                .first()
                .map(|commit| commit.logical_commit_id.as_str()),
            expected_commit,
            "{name}"
        );
        assert_eq!(
            projection.visible_paths(),
            if stays_public { vec![path] } else { vec![] }
        );
        assert!(
            projection
                .commits
                .iter()
                .all(|commit| commit.logical_commit_id != "rv1")
        );
    }
}

#[test]
fn partial_history_redaction_keeps_narrowing_visibility_transition_for_intermediate_views() {
    let views = views_with(
        &["public", "agent", "private"],
        &[("agent", &["public", "agent"])],
    );
    let initial = config_with("public", &views, &[], None);
    let next = config_with(
        "public",
        &views,
        &[("/secret.txt", "private")],
        Some(("/secret.txt", "agent")),
    );

    for is_push in [false, true] {
        let mut repo = published_repo_with_public_file("leaked", "/secret.txt", "secret");
        repo.repo_config = initial.clone();
        if is_push {
            apply_reviewed_update_to_repo(
                &mut repo,
                reviewed_update(
                    "3333333333333333333333333333333333333333",
                    "narrow after partial redaction",
                    vec![reviewed_change("/.scope/runs/test.yml", Some("name: Test"))],
                    Some(initial.clone()),
                    next.clone(),
                ),
            )
            .unwrap();
        } else {
            update(&mut repo, next.clone());
        }

        let public = project(&repo, "public");
        assert!(public.visible_paths().is_empty() && public.commits.is_empty());
        assert!(
            project(&repo, "agent").visible_paths().is_empty(),
            "is_push={is_push}"
        );
        let change = &repo.visibility_change_sets[0].changes[0];
        assert_eq!(
            (&change.old_label, &change.new_label),
            (&zone("agent"), &zone("private")),
            "is_push={is_push}"
        );
    }
}

#[test]
fn redaction_hides_a_file_from_a_view_that_read_its_target_only_before_a_transition() {
    let zones = ["public", "partners", "shared", "open", "private"];
    let historical = views_with(
        &zones,
        &[
            ("partners", &["partners", "shared"]),
            ("shared", &["shared"]),
            ("open", &["open", "partners", "shared"]),
        ],
    );
    let current = views_with(
        &zones,
        &[
            ("partners", &["partners", "shared"]),
            ("shared", &["shared"]),
            ("open", &["open", "shared"]),
        ],
    );
    let mut repo = repo_under(&historical, &[("/notes.md", "shared")]);
    repo.graph.commits.push(commit(
        "rv1",
        "shared notes",
        added("/notes.md", zone("shared"), "shared notes"),
    ));
    repo.live_files
        .insert(path("/notes.md"), blob("shared notes"));
    update(
        &mut repo,
        config_with("private", &current, &[("/notes.md", "shared")], None),
    );

    update(
        &mut repo,
        config_with(
            "private",
            &current,
            &[("/notes.md", "partners")],
            Some(("/notes.md", "partners")),
        ),
    );

    assert_eq!(repo.graph.commits[0].changes[0].label, private_zone());
    let open = project(&repo, "open");
    assert!(
        open.commits
            .iter()
            .flat_map(|commit| &commit.changes)
            .all(|change| change.path != path("/notes.md")),
        "{open:#?}"
    );
    assert_eq!(project(&repo, "partners").visible_paths(), ["/notes.md"]);
}

#[test]
fn redaction_before_a_transition_stops_preserving_later_merges_in_the_view_that_lost_history() {
    let zones = ["public", "ops", "agent", "private"];
    let historical = views_with(&zones, &[("ops", &["ops"]), ("agent", &["agent", "ops"])]);
    let current = views_with(&zones, &[("ops", &["ops"]), ("agent", &["agent"])]);
    let rules = [("/ops.md", "ops"), ("/agent.md", "agent")];
    let mut repo = repo_under(&historical, &rules);
    repo.graph.commits.push(commit(
        "rv1",
        "ops notes",
        added("/ops.md", zone("ops"), "ops notes"),
    ));
    repo.live_files.insert(path("/ops.md"), blob("ops notes"));
    update(&mut repo, config_with("private", &current, &rules, None));

    let agent_head = project(&repo, "agent")
        .commits
        .last()
        .map(|commit| commit.projected_id.clone())
        .unwrap();
    let mut merge = commit(
        "rv2",
        "agent request",
        added("/agent.md", zone("agent"), "agent notes"),
    );
    merge.origin = LogicalCommitOrigin::RequestMerge {
        request_id: "request-1".to_string(),
        view: view("agent"),
        base_oid: agent_head.clone(),
        parent_oids: vec![agent_head.clone()],
        request_head_oid: "native-head".to_string(),
        preserve_commits: true,
        commits: vec![NativeRequestCommit {
            oid: "native-head".to_string(),
            parent_oids: vec![agent_head],
            tree_oid: "native-tree".to_string(),
            changed_paths: vec![path("/agent.md")],
        }],
    };
    repo.graph.commits.push(merge);
    repo.live_files
        .insert(path("/agent.md"), blob("agent notes"));
    assert!(project(&repo, "agent").preserves_git_commits());

    update(
        &mut repo,
        config_with("private", &current, &rules, Some(("/ops.md", "private"))),
    );

    assert!(matches!(
        &repo.graph.commits[1].origin,
        LogicalCommitOrigin::RequestMerge {
            preserve_commits: false,
            ..
        }
    ));
    let agent = project(&repo, "agent");
    assert!(
        agent
            .commits
            .iter()
            .all(|commit| matches!(commit.materialization, ProjectionMaterialization::Generate))
    );
    for (index, commit) in agent.commits.iter().enumerate() {
        assert_eq!(
            commit.parent_projected_id.as_ref(),
            index
                .checked_sub(1)
                .map(|parent| &agent.commits[parent].projected_id),
            "{agent:#?}"
        );
    }
    assert_eq!(agent.visible_paths(), ["/agent.md"]);
}

fn repo_where_agent_gains_vault_with_notes_in(notes_zone: &str) -> (Repository, Views) {
    let historical = views_with(
        &["public", "vault", "agent", "private"],
        &[("agent", &["public", "agent"])],
    );
    let current = views_with(
        &["public", "vault", "secret", "agent", "private"],
        &[("agent", &["public", "agent", "vault"])],
    );
    let rules = [("/notes.md", notes_zone), ("/agent.md", "agent")];
    let mut repo = repo_under(&historical, &rules);
    repo.graph.commits.push(commit(
        "rv1",
        "old notes",
        added("/notes.md", zone(notes_zone), "OLD"),
    ));
    repo.live_files.insert(path("/notes.md"), blob("OLD"));
    update(&mut repo, config_with("private", &current, &rules, None));
    (repo, current)
}

fn redact_notes_to_secret(repo: &mut Repository, current: &Views) {
    update(
        repo,
        config_with(
            "private",
            current,
            &[("/notes.md", "secret"), ("/agent.md", "agent")],
            Some(("/notes.md", "secret")),
        ),
    );
}

fn assert_agent_never_sees_notes(repo: &Repository) {
    let agent = project(repo, "agent");
    assert!(
        agent
            .commits
            .iter()
            .flat_map(|commit| &commit.changes)
            .all(|change| change.path != path("/notes.md")),
        "{agent:#?}"
    );
}

#[test]
fn redaction_hides_history_relabelled_to_a_full_only_zone_that_a_view_gains_later() {
    let (mut repo, current) = repo_where_agent_gains_vault_with_notes_in("public");
    repo.graph.commits.push(commit(
        "rv2",
        "new notes",
        change(
            "/notes.md",
            zone("public"),
            Some(blob("OLD")),
            Some(blob("NEW")),
        ),
    ));
    repo.live_files.insert(path("/notes.md"), blob("NEW"));

    redact_notes_to_secret(&mut repo, &current);

    assert_eq!(repo.graph.commits[0].changes[0].label, zone("vault"));
    assert_agent_never_sees_notes(&repo);
}

#[test]
fn redaction_hides_a_zone_a_view_gained_and_stops_preserving_its_later_merges() {
    let (mut repo, current) = repo_where_agent_gains_vault_with_notes_in("vault");
    let agent_head = project(&repo, "agent")
        .commits
        .last()
        .map(|commit| commit.projected_id.clone())
        .unwrap();
    let mut merge = commit(
        "rv2",
        "agent request",
        added("/agent.md", zone("agent"), "agent notes"),
    );
    merge.origin = LogicalCommitOrigin::RequestMerge {
        request_id: "request-1".to_string(),
        view: view("agent"),
        base_oid: agent_head.clone(),
        parent_oids: vec![agent_head.clone()],
        request_head_oid: "native-head".to_string(),
        preserve_commits: true,
        commits: vec![NativeRequestCommit {
            oid: "native-head".to_string(),
            parent_oids: vec![agent_head],
            tree_oid: "native-tree".to_string(),
            changed_paths: vec![path("/agent.md")],
        }],
    };
    repo.graph.commits.push(merge);
    repo.live_files
        .insert(path("/agent.md"), blob("agent notes"));
    let agent = project(&repo, "agent");
    assert!(agent.preserves_git_commits());
    assert_eq!(agent.visible_paths(), ["/agent.md", "/notes.md"]);

    redact_notes_to_secret(&mut repo, &current);

    assert!(matches!(
        &repo.graph.commits[1].origin,
        LogicalCommitOrigin::RequestMerge {
            preserve_commits: false,
            ..
        }
    ));
    assert_agent_never_sees_notes(&repo);
    let agent = project(&repo, "agent");
    assert!(
        agent
            .commits
            .iter()
            .all(|commit| matches!(commit.materialization, ProjectionMaterialization::Generate))
    );
    assert_eq!(agent.visible_paths(), ["/agent.md"]);
}
