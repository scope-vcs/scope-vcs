use super::*;
use crate::support::public_rule;
use scope_domain::{
    error::DomainErrorKind,
    projection::ProjectedCommit,
    projection_views::projected_files,
    repository::collaboration::{RepositoryMember, RepositoryMemberPermissions},
    views::{ViewDefinition, ViewReaders, ViewZones, ViewsTransition},
};

fn view_id(value: &str) -> ViewId {
    ViewId::parse(value).unwrap()
}

fn views_with(custom: &[(&str, &str, &[&str])]) -> Views {
    let zones = std::iter::once("public")
        .chain(custom.iter().map(|(id, _, _)| *id))
        .chain(["private"])
        .collect::<Vec<_>>();
    builtin_views_with(
        &zones,
        custom
            .iter()
            .map(|(id, name, includes)| {
                let zones = std::iter::once(*id)
                    .chain(includes.iter().copied())
                    .collect::<Vec<_>>();
                assigned_view(id, name, &zones)
            })
            .collect(),
    )
}

fn config_with(views: Views, rules: &[(&str, &str)]) -> RepoConfig {
    let mut config = RepoConfig::with_default_zone(private_zone());
    config.views = views;
    config.files.rules = rules
        .iter()
        .map(|(path, id)| RepoConfigFileRule {
            path: path.to_string(),
            zone: zone(id),
        })
        .collect();
    config.validate().unwrap();
    config
}

fn update(repo: &mut Repository, config: RepoConfig) -> Result<bool, ReviewedUpdateError> {
    update_with_open_requests(repo, config, &[])
}

fn update_with_open_requests(
    repo: &mut Repository,
    config: RepoConfig,
    open_requests: &[(&str, usize)],
) -> Result<bool, ReviewedUpdateError> {
    apply_reviewed_config_to_repo(
        repo,
        ReviewedConfigUpdateInput {
            occurred_at_unix: 1_788_700_000,
            author_id: "owner".to_string(),
            config,
            open_requests_by_view: open_requests
                .iter()
                .map(|(view, count)| (view_id(view), *count))
                .collect(),
        },
    )
}

fn refusal(result: Result<bool, ReviewedUpdateError>) -> String {
    match result {
        Err(ReviewedUpdateError::Domain(error)) => {
            assert_eq!(error.kind, DomainErrorKind::Conflict);
            error.message
        }
        other => panic!("expected a conflict, got {other:?}"),
    }
}

fn member(view: &str) -> RepositoryMember {
    RepositoryMember {
        repo_id: "owner/repo".to_string(),
        user_id: "member".to_string(),
        permissions: RepositoryMemberPermissions {
            can_push: false,
            can_change_file_visibility: false,
            view: view_id(view),
        },
        created_at_unix: 1,
        updated_at_unix: 1,
    }
}

fn repo_with_files() -> Repository {
    let mut repo = published_test_repo(private_zone());
    let mut initial = commit(
        "rv1",
        "initial",
        added("/README.md", public_zone(), "readme"),
    );
    initial
        .changes
        .push(added("/src/main.rs", private_zone(), "main"));
    initial
        .changes
        .push(added("/notes.md", private_zone(), "notes"));
    repo.graph.commits.push(initial);
    for (file, content) in [
        ("/README.md", "readme"),
        ("/src/main.rs", "main"),
        ("/notes.md", "notes"),
    ] {
        repo.live_files.insert(path(file), blob(content));
    }
    repo.repo_config = config_with(Views::builtin(), &[("/README.md", "public")]);
    repo.policy
        .add_rule(public_rule(path("/README.md")), &Views::builtin())
        .unwrap();
    repo
}

fn member_paths(repo: &Repository) -> Vec<String> {
    let access = repo.access_for_user_id("member");
    projected_files(
        repo,
        repo.repo_config.views(),
        access.view.as_ref().unwrap(),
    )
    .into_iter()
    .map(|file| file.path.as_str().to_string())
    .collect()
}

fn agent_projection(repo: &Repository) -> Vec<ProjectedCommit> {
    project_graph(
        &repo.graph,
        &repo.visibility_change_sets,
        repo.repo_config.views(),
        &view_id("agent"),
    )
    .commits
}

#[test]
fn a_view_that_starts_including_another_gets_one_boundary_of_the_entering_files() {
    let mut first = commit("rv1", "first", added("/README.md", public_zone(), "readme"));
    first
        .changes
        .push(added("/secret.md", private_zone(), "secret"));
    let source = graph(vec![
        first,
        commit("rv2", "second", added("/docs.md", public_zone(), "docs")),
    ]);
    let without = views_with(&[("agent", "Agent", &[])]);
    let with_public = views_with(&[("agent", "Agent", &["public"])]);
    let transition = |id: &str, anchor: &str, before: &Views, after: &Views| {
        VisibilityChangeSet::new(
            id.to_string(),
            Some(anchor.to_string()),
            None,
            "owner".to_string(),
            Vec::new(),
            Some(ViewsTransition {
                before: before.clone(),
                after: after.clone(),
            }),
        )
        .unwrap()
    };
    let sets = vec![transition("include", "rv1", &without, &with_public)];
    let projection = project_graph(&source, &sets, &with_public, &view_id("agent"));

    let boundaries = projection
        .commits
        .iter()
        .filter(|commit| commit.visibility_change_set_id.is_some())
        .collect::<Vec<_>>();
    assert_eq!(boundaries.len(), 1);
    assert_eq!(boundaries[0].message, "Projection view boundary");
    assert_eq!(
        boundaries[0].visibility_change_set_id.as_deref(),
        Some("include")
    );
    assert_eq!(
        boundaries[0]
            .changes
            .iter()
            .map(|change| (change.path.as_str(), change.new_content.clone()))
            .collect::<Vec<_>>(),
        [("/README.md", Some(blob("readme")))]
    );
    assert_eq!(projection.commits.len(), 2);
    assert_eq!(projection.visible_paths(), ["/README.md", "/docs.md"]);

    let mut later = sets.clone();
    later.push(transition("exclude", "rv2", &with_public, &without));
    let projection = project_graph(&source, &later, &without, &view_id("agent"));
    let leaving = projection.commits.last().unwrap();
    assert_eq!(leaving.visibility_change_set_id.as_deref(), Some("exclude"));
    assert!(
        leaving
            .changes
            .iter()
            .all(|change| change.new_content.is_none())
    );
    assert!(projection.visible_paths().is_empty());

    for view in [public(), private()] {
        assert_eq!(
            project_graph(&source, &sets, &with_public, &view),
            project_graph(&source, &[], &Views::builtin(), &view)
        );
    }
}

#[test]
fn an_agent_member_reads_exactly_the_public_and_agent_files() {
    let mut repo = repo_with_files();
    let agent_views = views_with(&[("agent", "Agent", &["public"])]);
    assert!(
        update(
            &mut repo,
            config_with(
                agent_views.clone(),
                &[("/README.md", "public"), ("/src/**", "agent")]
            )
        )
        .unwrap()
    );
    let set = repo.visibility_change_sets.last().unwrap();
    assert_eq!(set.views.as_ref().unwrap().after, agent_views);
    assert_eq!(set.changes.len(), 1);
    assert_eq!(set.changes[0].new_label, zone("agent"));

    let assigned = member("agent");
    assigned.permissions.validate(&agent_views).unwrap();
    let mut pushing = assigned.permissions.clone();
    pushing.can_push = true;
    pushing.validate(&agent_views).unwrap();
    let mut relabelling = assigned.permissions.clone();
    relabelling.can_change_file_visibility = true;
    assert!(relabelling.validate(&agent_views).is_err());
    repo.collaboration.members.push(assigned);

    let access = repo.access_for_user_id("member");
    assert_eq!(access.view, Some(view_id("agent")));
    assert!(repo.can_read_view(&access, &public()));
    assert!(repo.can_read_view(&access, &view_id("agent")));
    assert!(!repo.can_read_view(&access, &private()));
    assert_eq!(member_paths(&repo), ["/README.md", "/src/main.rs"]);
}

#[test]
fn renaming_a_view_records_no_change_and_keeps_every_projected_commit() {
    let mut repo = repo_with_files();
    update(
        &mut repo,
        config_with(
            views_with(&[("agent", "Agent", &["public"])]),
            &[("/README.md", "public"), ("/src/**", "agent")],
        ),
    )
    .unwrap();
    let sets = repo.visibility_change_sets.len();
    let before = agent_projection(&repo);

    assert!(
        update(
            &mut repo,
            config_with(
                views_with(&[("agent", "Coding agents", &["public"])]),
                &[("/README.md", "public"), ("/src/**", "agent")],
            ),
        )
        .unwrap()
    );
    assert_eq!(repo.visibility_change_sets.len(), sets);
    assert_eq!(agent_projection(&repo), before);
    assert_eq!(
        repo.repo_config.views().display_name(&view_id("agent")),
        "Coding agents"
    );
}

#[test]
fn including_a_new_view_appends_one_boundary_commit() {
    let mut repo = repo_with_files();
    let rules = [
        ("/README.md", "public"),
        ("/src/**", "agent"),
        ("/notes.md", "docs"),
    ];
    update(
        &mut repo,
        config_with(
            views_with(&[("agent", "Agent", &["public"]), ("docs", "Docs", &[])]),
            &rules,
        ),
    )
    .unwrap();
    let before = agent_projection(&repo);

    update(
        &mut repo,
        config_with(
            views_with(&[
                ("agent", "Agent", &["public", "docs"]),
                ("docs", "Docs", &[]),
            ]),
            &rules,
        ),
    )
    .unwrap();
    let after = agent_projection(&repo);
    assert_eq!(after[..before.len()], before[..]);
    assert_eq!(after.len(), before.len() + 1);
    let boundary = after.last().unwrap();
    assert_eq!(boundary.message, "Projection view boundary");
    assert_eq!(
        boundary.parent_projected_id,
        before.last().map(|commit| commit.projected_id.clone())
    );
    assert_eq!(
        boundary
            .changes
            .iter()
            .map(|change| change.path.as_str())
            .collect::<Vec<_>>(),
        ["/notes.md"]
    );
}

#[test]
fn removing_a_view_or_zone_waits_until_nothing_depends_on_it() {
    let mut repo = repo_with_files();
    let agent_views = views_with(&[("agent", "Agent", &["public"])]);
    update(
        &mut repo,
        config_with(
            agent_views,
            &[("/README.md", "public"), ("/src/**", "agent")],
        ),
    )
    .unwrap();
    repo.collaboration.members.push(member("agent"));
    let without_view = |rules: &[(&str, &str)]| {
        config_with(
            builtin_views_with(&["public", "agent", "private"], Vec::new()),
            rules,
        )
    };
    let removed = config_with(Views::builtin(), &[("/README.md", "public")]);

    assert_eq!(
        refusal(update(
            &mut repo,
            without_view(&[("/README.md", "public"), ("/src/**", "agent")])
        )),
        "view Agent cannot be removed because members are still assigned to it"
    );
    repo.collaboration.members[0].permissions.view = public();
    assert!(
        update(
            &mut repo,
            without_view(&[("/README.md", "public"), ("/src/**", "agent")])
        )
        .unwrap()
    );
    assert_eq!(
        refusal(update(&mut repo, removed.clone())),
        "zone agent cannot be removed because files are still labelled with it"
    );
    update(&mut repo, without_view(&[("/README.md", "public")])).unwrap();

    let mut still_named = removed.clone();
    still_named.files.rules.push(RepoConfigFileRule {
        path: "/docs/**".to_string(),
        zone: zone("agent"),
    });
    let mut still_default = removed.clone();
    still_default.files.default = zone("agent");
    let mut still_redacted = removed.clone();
    still_redacted.history.rewrites.push(HistoryRewriteRequest {
        path: "/notes.md".into(),
        action: HistoryRewriteAction::RedactHistory { to: zone("agent") },
    });
    for (config, reason) in [
        (still_named, "a file rule still names it"),
        (still_default, "it is still the default zone for new files"),
        (still_redacted, "a history rewrite still targets it"),
    ] {
        assert_eq!(
            refusal(update(&mut repo, config)),
            format!("zone agent cannot be removed because {reason}")
        );
    }

    assert!(update(&mut repo, removed).unwrap());
    let set = repo.visibility_change_sets.last().unwrap();
    assert_eq!(set.views.as_ref().unwrap().after, Views::builtin());
    assert_eq!(member_paths(&repo), ["/README.md"]);
}

#[test]
fn removing_a_view_waits_until_no_request_is_open_in_it() {
    let mut repo = repo_with_files();
    let agent_views = views_with(&[("agent", "Agent", &["public"])]);
    update(
        &mut repo,
        config_with(agent_views, &[("/README.md", "public")]),
    )
    .unwrap();
    let removed = config_with(Views::builtin(), &[("/README.md", "public")]);

    assert_eq!(
        refusal(update_with_open_requests(
            &mut repo,
            removed.clone(),
            &[("public", 3), ("agent", 1)],
        )),
        "view Agent cannot be removed because requests are still open in it"
    );
    assert!(update_with_open_requests(&mut repo, removed, &[("public", 3), ("agent", 0)]).unwrap());
}

#[test]
fn a_relabel_hidden_from_its_push_still_enters_when_the_view_starts_including_its_label() {
    let mut first = commit("rv1", "first", added("/README.md", public_zone(), "readme"));
    first
        .changes
        .push(added("/tool.rs", private_zone(), "tool"));
    let source = graph(vec![
        first,
        commit("rv2", "second", added("/tool.rs", zone("ops"), "tool v2")),
    ]);
    let before = views_with(&[("ops", "Ops", &[]), ("agent", "Agent", &["public"])]);
    let after = views_with(&[("ops", "Ops", &[]), ("agent", "Agent", &["public", "ops"])]);
    let push = VisibilityChangeSet::new(
        "relabel".to_string(),
        Some("rv2".to_string()),
        Some("rv2".to_string()),
        "owner".to_string(),
        vec![scope_domain::visibility_changes::VisibilityChange {
            path: path("/tool.rs"),
            old_label: private_zone(),
            new_label: zone("ops"),
            current_content: Some(blob("tool v2")),
        }],
        Some(ViewsTransition {
            before: before.clone(),
            after,
        }),
    )
    .unwrap();

    let projection = project_graph(&source, &[push], &before, &view_id("agent"));

    let boundary = projection
        .commits
        .iter()
        .find(|commit| commit.visibility_change_set_id.as_deref() == Some("relabel"))
        .expect("the push's boundary commit");
    assert_eq!(
        boundary
            .changes
            .iter()
            .map(|change| (change.path.as_str(), change.new_content.clone()))
            .collect::<Vec<_>>(),
        [("/tool.rs", Some(blob("tool v2")))]
    );
    assert_eq!(projection.visible_paths(), ["/README.md", "/tool.rs"]);
}

#[test]
fn a_views_transition_survives_a_public_history_redaction() {
    let mut repo = repo_with_files();
    let separate = views_with(&[("ops", "Ops", &[]), ("agent", "Agent", &["public"])]);
    update(
        &mut repo,
        config_with(separate, &[("/README.md", "public")]),
    )
    .unwrap();
    let joined = views_with(&[("ops", "Ops", &[]), ("agent", "Agent", &["public", "ops"])]);
    update(
        &mut repo,
        config_with(joined.clone(), &[("/README.md", "public")]),
    )
    .unwrap();
    let transitions = |repo: &Repository| {
        repo.visibility_change_sets
            .iter()
            .filter(|set| set.views.is_some())
            .count()
    };
    assert_eq!(transitions(&repo), 2);
    assert!(
        repo.visibility_change_sets
            .last()
            .is_some_and(|set| set.changes.is_empty() && set.views.is_some())
    );

    let mut redacting = config_with(joined, &[]);
    redacting.history.rewrites = vec![scope_domain::repo_config::HistoryRewriteRequest {
        path: "/README.md".to_string(),
        action: scope_domain::repo_config::HistoryRewriteAction::RedactHistory {
            to: private_zone(),
        },
    }];
    update(&mut repo, redacting).unwrap();

    assert_eq!(transitions(&repo), 2);
    assert_eq!(
        agent_projection(&repo).len(),
        project_graph(
            &repo.graph,
            &repo.visibility_change_sets,
            &Views::builtin(),
            &view_id("agent")
        )
        .commits
        .len()
    );
}

#[test]
fn a_file_hidden_from_a_custom_view_stays_hidden_after_a_history_redaction() {
    let mut repo = repo_with_files();
    let views = views_with(&[("ops", "Ops", &[]), ("agent", "Agent", &["public", "ops"])]);
    update(
        &mut repo,
        config_with(
            views.clone(),
            &[("/README.md", "public"), ("/notes.md", "ops")],
        ),
    )
    .unwrap();
    repo.graph.commits.push(commit(
        "rv2",
        "ops notes",
        added("/notes.md", zone("ops"), "ops notes"),
    ));
    repo.live_files.insert(path("/notes.md"), blob("ops notes"));
    update(
        &mut repo,
        config_with(views.clone(), &[("/README.md", "public")]),
    )
    .unwrap();
    let agent_paths = |repo: &Repository| {
        project_graph(
            &repo.graph,
            &repo.visibility_change_sets,
            &Views::builtin(),
            &view_id("agent"),
        )
        .visible_paths()
    };
    assert_eq!(agent_paths(&repo), ["/README.md"]);

    let mut redacting = config_with(views, &[("/README.md", "public")]);
    redacting.history.rewrites = vec![scope_domain::repo_config::HistoryRewriteRequest {
        path: "/notes.md".to_string(),
        action: scope_domain::repo_config::HistoryRewriteAction::RedactHistory {
            to: private_zone(),
        },
    }];
    update(&mut repo, redacting).unwrap();

    assert_eq!(agent_paths(&repo), ["/README.md"]);
}

#[test]
fn the_full_view_cannot_hand_its_role_to_another_view() {
    let mut repo = repo_with_files();
    let view = |id: ViewId, name: &str, zones: ViewZones, readers| ViewDefinition {
        id,
        name: name.into(),
        zones,
        readers,
    };
    let demoted = Views::new(
        vec![public_zone(), private_zone()],
        vec![
            view(
                public(),
                "Public",
                ViewZones::Some(Default::default()),
                ViewReaders::Assigned,
            ),
            view(
                private(),
                "Private",
                ViewZones::Some(Default::default()),
                ViewReaders::Anyone,
            ),
            view(
                view_id("root"),
                "Root",
                ViewZones::All,
                ViewReaders::Assigned,
            ),
        ],
    )
    .unwrap();

    assert_eq!(
        refusal(update(
            &mut repo,
            config_with(demoted, &[("/README.md", "public")])
        )),
        "view Private must remain the full view"
    );
    assert_eq!(repo.repo_config.views(), &Views::builtin());
    assert!(repo.visibility_change_sets.is_empty());
}
