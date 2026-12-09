use crate::support::{
    assigned_view, builtin_views_with, private, private_rule, private_zone, public, public_zone,
    zone,
};
use scope_domain::views::{ViewId, Views, ZoneId};
use scope_domain::{
    account::UserAccount,
    content::SourceBlob,
    policy::ScopePath,
    projection::{
        FileChange, LogicalCommit, ProjectionMaterialization, SourceGraph, project_graph,
    },
    projection::{LogicalCommitOrigin, NativeRequestCommit},
    repo_config::{HistoryRewriteAction, HistoryRewriteRequest, RepoConfig, RepoConfigFileRule},
    repository::{RepoLifecycleState, Repository},
    reviewed_updates::{
        config::{ReviewedConfigUpdateInput, apply_reviewed_config_to_repo},
        error::ReviewedUpdateError,
    },
    visibility_changes::{VisibilityChange, VisibilityChangeSet},
};

mod history_metadata;
mod history_rewrite_baselines;
mod rules;
mod views;

fn blob(content: &str) -> SourceBlob {
    SourceBlob {
        content_ref: scope_domain::content_ref::ContentRef::blob_sha256(content),
        sha256: format!("sha256:{content}"),
        git_oid: format!("git:{content}"),
        git_file_mode: "100644".to_string(),
        size_bytes: content.len() as u64,
    }
}

fn path(value: &str) -> ScopePath {
    ScopePath::parse(value).unwrap()
}

fn change(
    path_value: &str,
    visibility: ZoneId,
    old_content: Option<SourceBlob>,
    new_content: Option<SourceBlob>,
) -> FileChange {
    FileChange {
        label: visibility,
        path: path(path_value),
        old_content,
        new_content,
    }
}

fn added(path_value: &str, visibility: ZoneId, content: &str) -> FileChange {
    change(path_value, visibility, None, Some(blob(content)))
}

fn commit(id: &str, message: &str, change: FileChange) -> LogicalCommit {
    LogicalCommit {
        occurred_at_unix: None,
        id: id.to_string(),
        origin: LogicalCommitOrigin::CanonicalPush {
            source_head_oid: id.to_string(),
        },
        author_id: "owner".to_string(),
        message: message.to_string(),
        changes: vec![change],
    }
}

fn graph(commits: Vec<LogicalCommit>) -> SourceGraph {
    SourceGraph {
        repo_id: "scope".to_string(),
        commits,
    }
}

fn visibility_event(
    id: &str,
    after_commit_id: Option<&str>,
    source_commit_id: Option<&str>,
    path_value: &str,
    new_label: ZoneId,
    current_content: SourceBlob,
) -> VisibilityChangeSet {
    VisibilityChangeSet {
        occurred_at_unix: None,
        id: id.to_string(),
        anchor_commit_id: after_commit_id.map(str::to_string),
        source_update_id: source_commit_id.map(str::to_string),
        author_id: "owner".to_string(),
        changes: vec![VisibilityChange {
            path: path(path_value),
            old_label: if new_label == public_zone() {
                private_zone()
            } else {
                public_zone()
            },
            new_label,
            current_content: Some(current_content),
        }],
        views: None,
    }
}

type EventSpec<'a> = (&'a str, Option<&'a str>, Option<&'a str>, ZoneId, &'a str);

fn project_timeline(
    path_value: &str,
    versions: &[(&str, ZoneId, &str)],
    event_specs: &[EventSpec<'_>],
) -> scope_domain::projection::Projection {
    let commits = versions
        .iter()
        .enumerate()
        .map(|(index, (id, visibility, content))| {
            let previous_content = index.checked_sub(1).map(|index| blob(versions[index].2));
            commit(
                id,
                content,
                change(
                    path_value,
                    visibility.clone(),
                    previous_content,
                    Some(blob(content)),
                ),
            )
        })
        .collect();
    let graph = graph(commits);
    let events = event_specs
        .iter()
        .map(|(id, after, source, visibility, content)| {
            visibility_event(
                id,
                *after,
                *source,
                path_value,
                visibility.clone(),
                blob(content),
            )
        })
        .collect::<Vec<_>>();
    project_graph(&graph, &events, &Views::builtin(), &public())
}

fn published_test_repo(default_visibility: ZoneId) -> Repository {
    let owner = UserAccount {
        id: "owner".to_string(),
        handle: "owner".to_string(),
        email: "owner@example.com".to_string(),
        email_verified: true,
    };
    let mut repo = Repository::new(&owner, "repo", default_visibility, "repoi_test").unwrap();
    repo.record.lifecycle_state = RepoLifecycleState::Ready;
    repo
}

fn published_repo_with_public_file(message: &str, path: &str, content: &str) -> Repository {
    let mut repo = published_test_repo(public_zone());
    let content = blob(content);
    repo.graph.commits.push(commit(
        "rv1",
        message,
        change(path, public_zone(), None, Some(content.clone())),
    ));
    repo.live_files.insert(self::path(path), content);
    repo
}

fn config(default: ZoneId, rule: Option<(&str, ZoneId)>, rewrite_path: Option<&str>) -> RepoConfig {
    let mut config = RepoConfig::with_default_zone(default);
    config.files.rules = rule
        .into_iter()
        .map(|(path, zone)| RepoConfigFileRule {
            path: path.to_string(),
            zone,
        })
        .collect();
    config.history.rewrites = rewrite_path
        .into_iter()
        .map(|path| HistoryRewriteRequest {
            path: path.to_string(),
            action: HistoryRewriteAction::RedactHistory { to: private_zone() },
        })
        .collect();
    config.validate().unwrap();
    config
}

#[test]
fn built_in_view_ids_keep_existing_projected_commit_ids() {
    let source = graph(vec![commit(
        "rv1",
        "Initial update",
        added("/README.md", public_zone(), "readme"),
    )]);
    for (view, expected) in [
        (public(), "pv_public_rv1_1"),
        (private(), "pv_private_rv1_1"),
    ] {
        let projection = project_graph(&source, &[], &Views::builtin(), &view);
        assert_eq!(projection.commits[0].projected_id, expected);
    }
}

#[test]
fn config_only_update_changes_policy_without_content_commit() {
    let mut repo = published_test_repo(private_zone());
    repo.graph.commits.push(commit(
        "rv1",
        "initial",
        added("/README.md", private_zone(), "hello"),
    ));
    repo.live_files.insert(path("/README.md"), blob("hello"));

    let changed = apply_reviewed_config_to_repo(
        &mut repo,
        ReviewedConfigUpdateInput {
            occurred_at_unix: 1_788_700_000,
            author_id: "owner".to_string(),
            open_requests_by_view: Default::default(),
            config: config(private_zone(), Some(("/README.md", public_zone())), None),
        },
    )
    .unwrap();

    assert!(changed);
    assert_eq!(repo.graph.commits.len(), 1);
    assert_eq!(
        repo.policy.label(&path("/README.md"), &Views::builtin()),
        public_zone()
    );
    assert_eq!(repo.visibility_change_sets.len(), 1);
    assert_eq!(repo.visibility_change_sets[0].source_update_id, None);
    assert_eq!(
        repo.visibility_change_sets[0].occurred_at_unix,
        Some(1_788_700_000)
    );
    assert_eq!(
        repo.repo_config.label_for_path(&path("/README.md")),
        public_zone()
    );
}

#[test]
fn public_projection_contains_only_visible_paths_from_mixed_commit() {
    let mut mixed = commit("rv1", "mixed", added("/README.md", public_zone(), "hello"));
    mixed
        .changes
        .push(added("/internal/model.rs", private_zone(), "secret"));
    let graph = graph(vec![mixed]);

    let projection = project_graph(&graph, &[], &Views::builtin(), &public());

    assert_eq!(projection.commits.len(), 1);
    assert_eq!(projection.visible_paths(), vec!["/README.md"]);
    assert_eq!(projection.commits[0].message, "Projected public update");
    assert!(projection.commits[0].author.is_none());
}

#[test]
fn public_request_origin_expands_to_exact_native_commits_only_in_public_view() {
    let mut request_merge = commit(
        "rv_merge_canonical",
        "merge public request",
        added("/README.md", public_zone(), "contributor version"),
    );
    request_merge.origin = LogicalCommitOrigin::RequestMerge {
        request_id: "request-1".to_string(),
        view: public(),
        base_oid: "base".to_string(),
        parent_oids: vec!["base".to_string()],
        request_head_oid: "r2".to_string(),
        preserve_commits: true,
        commits: vec![
            NativeRequestCommit {
                oid: "r1".to_string(),
                parent_oids: vec!["base".to_string()],
                tree_oid: "tree-1".to_string(),
                changed_paths: vec![ScopePath::parse("/README.md").unwrap()],
            },
            NativeRequestCommit {
                oid: "r2".to_string(),
                parent_oids: vec!["r1".to_string()],
                tree_oid: "tree-2".to_string(),
                changed_paths: vec![ScopePath::parse("/README.md").unwrap()],
            },
        ],
    };
    let graph = graph(vec![request_merge]);
    let public_projection = project_graph(&graph, &[], &Views::builtin(), &public());
    assert_eq!(
        public_projection
            .commits
            .iter()
            .map(|commit| commit.projected_id.as_str())
            .collect::<Vec<_>>(),
        ["r1", "r2"]
    );
    assert!(public_projection.commits[0].changes.is_empty());
    assert_eq!(public_projection.commits[1].changes.len(), 1);
    assert!(matches!(
        &public_projection.commits[0].materialization,
        ProjectionMaterialization::PreserveGitCommit { oid, .. } if oid == "r1"
    ));
    assert!(matches!(
        &public_projection.commits[1].materialization,
        ProjectionMaterialization::PreserveGitCommit { oid, .. } if oid == "r2"
    ));

    let private_projection = project_graph(&graph, &[], &Views::builtin(), &private());
    assert_eq!(private_projection.commits.len(), 1);
    assert_eq!(
        private_projection.commits[0].materialization,
        ProjectionMaterialization::Generate
    );

    let with_agent = builtin_views_with(
        &["public", "private"],
        vec![assigned_view("agent", "Agent", &["public"])],
    );
    let agent = project_graph(&graph, &[], &with_agent, &ViewId::parse("agent").unwrap());
    assert_eq!(agent.commits.len(), 1);
    assert_eq!(
        agent.commits[0].materialization,
        ProjectionMaterialization::Generate
    );
    assert_eq!(agent.visible_paths(), vec!["/README.md"]);
}

#[test]
fn public_projection_keeps_public_history_when_a_later_edit_is_private() {
    let graph = graph(vec![
        commit(
            "rv1",
            "public readme",
            added("/README.md", public_zone(), "public readme"),
        ),
        commit(
            "rv2",
            "private readme",
            change(
                "/README.md",
                private_zone(),
                Some(blob("public readme")),
                Some(blob("private readme")),
            ),
        ),
    ]);

    let projection = project_graph(&graph, &[], &Views::builtin(), &public());

    assert_eq!(projection.commits.len(), 1);
    assert_eq!(projection.commits[0].logical_commit_id, "rv1");
    assert_eq!(projection.visible_paths(), vec!["/README.md"]);
}

#[test]
fn public_projection_never_contains_tracked_workflow_definitions() {
    let graph = graph(vec![commit(
        "rv1",
        "add workflow",
        added("/.scope/runs/test.yml", public_zone(), "name: Test"),
    )]);

    let projection = project_graph(&graph, &[], &Views::builtin(), &public());

    assert!(projection.visible_paths().is_empty());
}

#[test]
fn public_projection_handles_reveal_and_private_gap_timelines() {
    let cases = [
        (
            vec![
                ("rv1", private_zone(), "draft"),
                ("rv2", public_zone(), "release"),
            ],
            vec![],
            vec!["rv2"],
        ),
        (
            vec![("rv1", private_zone(), "draft")],
            vec![("vis_1", Some("rv1"), None, public_zone(), "draft")],
            vec!["vis_1"],
        ),
        (
            vec![
                ("rv1", public_zone(), "v1"),
                ("rv2", private_zone(), "v2"),
                ("rv3", public_zone(), "v3"),
            ],
            vec![
                ("vis_1", Some("rv1"), Some("rv2"), private_zone(), "v2"),
                ("vis_2", None, Some("rv3"), public_zone(), "v3"),
            ],
            vec!["rv1", "rv2", "rv3"],
        ),
        (
            vec![("rv1", public_zone(), "readme")],
            vec![
                ("vis_1", Some("rv1"), None, private_zone(), "readme"),
                ("vis_2", Some("rv1"), None, public_zone(), "readme"),
            ],
            vec!["rv1", "vis_1", "vis_2"],
        ),
    ];
    for (versions, events, expected_ids) in cases {
        let projection = project_timeline("/file", &versions, &events);
        assert_eq!(
            projection
                .commits
                .iter()
                .map(|commit| commit.logical_commit_id.as_str())
                .collect::<Vec<_>>(),
            expected_ids
        );
        assert_eq!(projection.visible_paths(), vec!["/file"]);
    }
}
