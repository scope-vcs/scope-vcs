use super::*;

#[test]
fn config_only_rewrite_coalesces_its_visibility_baseline() {
    let mut repo = published_repo_with_public_file("initial", "/README.md", "hello");
    repo.policy
        .add_rule(
            crate::support::private_rule(path("/README.md")),
            &scope_domain::views::Views::builtin(),
        )
        .unwrap();
    repo.repo_config = config(
        crate::support::public(),
        Some(("/README.md", crate::support::private())),
        None,
    );

    apply_reviewed_config_to_repo(
        &mut repo,
        ReviewedConfigUpdateInput {
            occurred_at_unix: 1_788_700_000,
            author_id: "owner".to_string(),
            open_requests_by_view: Default::default(),
            config: config(crate::support::public(), None, Some("/README.md")),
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
        crate::support::private()
    );
    assert_eq!(
        repo.visibility_change_sets[0].changes[0].new_label,
        crate::support::public()
    );
}

#[test]
fn push_rewrite_coalesces_its_visibility_baseline() {
    let mut repo = published_repo_with_public_file("initial", "/README.md", "hello");
    let previous_config = config(
        crate::support::public(),
        Some(("/README.md", crate::support::private())),
        None,
    );
    repo.policy
        .add_rule(
            crate::support::private_rule(path("/README.md")),
            &scope_domain::views::Views::builtin(),
        )
        .unwrap();
    repo.repo_config = previous_config.clone();

    let mut update = reviewed_update(
        "2222222222222222222222222222222222222222",
        "redact and reveal",
        vec![reviewed_change("/.scope/runs/test.yml", Some("name: Test"))],
        Some(previous_config),
        config(crate::support::public(), None, Some("/README.md")),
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
                crate::support::private(),
                stays_public.then_some((path, crate::support::public())),
                Some(path),
            ),
        );

        let projection = project_repo(&repo, crate::support::public());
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
    use scope_domain::{
        repo_config::{
            HistoryRewriteAction, HistoryRewriteRequest, RepoConfigFileRule, RepoConfigHistory,
        },
        views::{ViewDefinition, ViewId, ViewIncludes, ViewReaders, Views},
    };
    use std::collections::BTreeSet;

    let agent = ViewId::parse("agent").unwrap();
    let mut definitions = Vec::<ViewDefinition>::from(Views::builtin());
    definitions.push(ViewDefinition {
        id: agent.clone(),
        name: "Agent".into(),
        includes: ViewIncludes::Some(BTreeSet::from([crate::support::public()])),
        readers: ViewReaders::Assigned,
    });
    let views = Views::new(definitions).unwrap();

    let mut initial_config = config(crate::support::public(), None, None);
    initial_config.views = views;

    let mut next_config = initial_config.clone();
    next_config.files.rules = vec![RepoConfigFileRule {
        path: "/secret.txt".into(),
        view: crate::support::private(),
    }];
    next_config.history = RepoConfigHistory {
        rewrites: vec![HistoryRewriteRequest {
            path: "/secret.txt".into(),
            action: HistoryRewriteAction::RedactHistory { to: agent.clone() },
        }],
    };

    for is_push in [false, true] {
        let mut repo = published_repo_with_public_file("leaked", "/secret.txt", "secret");
        repo.repo_config = initial_config.clone();
        if is_push {
            apply_reviewed_update_to_repo(
                &mut repo,
                reviewed_update(
                    "3333333333333333333333333333333333333333",
                    "narrow after partial redaction",
                    vec![reviewed_change("/.scope/runs/test.yml", Some("name: Test"))],
                    Some(initial_config.clone()),
                    next_config.clone(),
                ),
            )
            .unwrap();
        } else {
            apply_reviewed_config_to_repo(
                &mut repo,
                ReviewedConfigUpdateInput {
                    occurred_at_unix: 1_788_700_000,
                    author_id: "owner".to_string(),
                    open_requests_by_view: Default::default(),
                    config: next_config.clone(),
                },
            )
            .unwrap();
        }

        let public_projection = project_repo(&repo, crate::support::public());
        assert_eq!(public_projection.visible_paths(), Vec::<&str>::new());
        assert!(public_projection.commits.is_empty());

        let agent_projection = project_repo(&repo, agent.clone());
        assert_eq!(
            agent_projection.visible_paths(),
            Vec::<&str>::new(),
            "is_push={is_push}"
        );
        assert_eq!(
            repo.visibility_change_sets[0].changes[0].old_label, agent,
            "is_push={is_push}"
        );
        assert_eq!(
            repo.visibility_change_sets[0].changes[0].new_label,
            crate::support::private(),
            "is_push={is_push}"
        );
    }
}
