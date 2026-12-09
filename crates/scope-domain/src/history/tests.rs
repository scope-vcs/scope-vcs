use super::*;
use crate::{
    content_ref::ContentRef,
    projection::{
        FileChange, LabelledTree, ProjectionCursor, project_graph, project_graph_after,
        projection_delta_appends,
    },
    views::{ViewDefinition, ViewReaders, ViewZones, ZoneId},
    visibility_changes::VisibilityChange,
};

fn blob(value: &str) -> SourceBlob {
    SourceBlob {
        content_ref: ContentRef::blob_sha256(value),
        sha256: format!("sha256:{value}"),
        git_oid: format!("git:{value}"),
        git_file_mode: "100644".into(),
        size_bytes: value.len() as u64,
    }
}

fn path(value: &str) -> ScopePath {
    ScopePath::parse(value).unwrap()
}

fn file(name: &str, visibility: ZoneId, old: Option<&str>, new: Option<&str>) -> FileChange {
    FileChange {
        path: path(name),
        label: visibility,
        old_content: old.map(blob),
        new_content: new.map(blob),
    }
}

fn commit(id: &str, changes: Vec<FileChange>) -> LogicalCommit {
    LogicalCommit {
        occurred_at_unix: None,
        id: id.into(),
        origin: LogicalCommitOrigin::CanonicalPush {
            source_head_oid: id.into(),
        },
        author_id: "maintainer".into(),
        message: format!("Content of {id}"),
        changes,
    }
}

fn graph(commits: Vec<LogicalCommit>) -> SourceGraph {
    SourceGraph {
        repo_id: "owner/repo".into(),
        commits,
    }
}

fn visibility(
    id: &str,
    anchor: Option<&str>,
    source: Option<&str>,
    name: &str,
    new_label: ZoneId,
    content: Option<&str>,
) -> VisibilityChangeSet {
    VisibilityChangeSet::new(
        id.into(),
        anchor.map(str::to_string),
        source.map(str::to_string),
        "maintainer".into(),
        vec![VisibilityChange {
            path: path(name),
            old_label: if new_label == ZoneId::public() {
                ZoneId::private()
            } else {
                ZoneId::public()
            },
            new_label,
            current_content: content.map(blob),
        }],
        None,
    )
    .unwrap()
}

fn sources(view: &HistoryView) -> Vec<&str> {
    view.entries
        .iter()
        .map(|entry| entry.source_id.as_str())
        .collect()
}

#[test]
fn separated_visibility_and_content_fragments_are_one_action_with_exact_diff_bases() {
    let graph = graph(vec![
        commit(
            "first",
            vec![file("/doc", ZoneId::public(), None, Some("first public"))],
        ),
        commit(
            "intervening",
            vec![file(
                "/doc",
                ZoneId::public(),
                Some("first public"),
                Some("second public"),
            )],
        ),
        commit(
            "push",
            vec![
                file("/other", ZoneId::public(), None, Some("public addition")),
                file(
                    "/doc",
                    ZoneId::private(),
                    Some("second public"),
                    Some("private edit"),
                ),
            ],
        ),
    ]);
    let sets = vec![visibility(
        "hide",
        Some("first"),
        Some("push"),
        "/doc",
        ZoneId::private(),
        Some("private edit"),
    )];
    let public = history_view(&graph, &sets, &Views::builtin(), &ViewId::public());
    assert_eq!(sources(&public), ["push", "intervening", "first"]);
    let push = &public.entries[0];
    assert_eq!(push.parent_id.as_deref(), Some("intervening"));
    assert_eq!(push.files.len(), 1);
    assert_eq!(push.files[0].path, path("/other"));
    assert_eq!(push.visibility_changes.len(), 1);
    let boundary = push.visibility_changes[0].file.as_ref().unwrap();
    assert_eq!(boundary.old_content, Some(blob("first public")));
    assert_eq!(boundary.new_content, None);
    assert_eq!(boundary.kind, FileChangeKind::Deleted);
    assert_eq!(public.entries[1].files[0].old_content, None);
    assert_eq!(
        public.entries[1].files[0].new_content,
        Some(blob("second public"))
    );
    assert_eq!(push.author, None);
    assert_eq!(push.message, "Projected public update");
    assert!(
        !serde_json::to_string(&public)
            .unwrap()
            .contains("private edit")
    );

    let private = history_view(&graph, &sets, &Views::builtin(), &ViewId::private());
    assert_eq!(sources(&private), ["push", "intervening", "first"]);
    assert_eq!(private.entries[0].files.len(), 2);
    assert!(private.entries[0].visibility_changes[0].file.is_none());
    assert_eq!(
        private.entries[0].files[1].old_content,
        Some(blob("second public"))
    );
}

#[test]
fn private_events_and_empty_public_deletions_do_not_disclose_paths() {
    let graph = graph(vec![commit(
        "base",
        vec![file("/private", ZoneId::private(), None, Some("secret"))],
    )]);
    let sets = vec![visibility(
        "hide",
        Some("base"),
        None,
        "/private",
        ZoneId::private(),
        Some("secret"),
    )];
    let public = history_view(&graph, &sets, &Views::builtin(), &ViewId::public());
    assert!(public.entries.is_empty());
    let private = history_view(&graph, &sets, &Views::builtin(), &ViewId::private());
    assert_eq!(sources(&private), ["hide", "base"]);
    assert_eq!(private.entries[0].visibility_changes.len(), 1);
}

#[test]
fn standalone_visibility_time_is_recorded_privately_and_redacted_publicly() {
    let graph = graph(vec![commit(
        "push",
        vec![file("/doc", ZoneId::private(), None, Some("body"))],
    )]);
    let mut sets = vec![visibility(
        "publish",
        Some("push"),
        None,
        "/doc",
        ZoneId::public(),
        Some("body"),
    )];
    sets[0].occurred_at_unix = Some(1_700_000_000);
    let public = history_view(&graph, &sets, &Views::builtin(), &ViewId::public());
    assert_eq!(sources(&public), ["publish"]);
    assert_eq!(public.entries[0].author, None);
    assert_eq!(public.entries[0].occurred_at_unix, None);
    let private = history_view(&graph, &sets, &Views::builtin(), &ViewId::private());
    assert_eq!(sources(&private), ["publish", "push"]);
    assert_eq!(private.entries[0].occurred_at_unix, Some(1_700_000_000));
    sets[0].occurred_at_unix = Some(1_800_000_000);
    assert_eq!(
        history_view(&graph, &sets, &Views::builtin(), &ViewId::public()),
        public
    );
    assert_ne!(
        history_view(&graph, &sets, &Views::builtin(), &ViewId::private()).generation,
        private.generation
    );
}

#[test]
fn partial_public_push_does_not_disclose_its_occurrence_time() {
    let mut graph = graph(vec![commit(
        "push",
        vec![
            file("/public", ZoneId::public(), None, Some("visible")),
            file("/secret", ZoneId::private(), None, Some("hidden")),
        ],
    )]);
    graph.commits[0].occurred_at_unix = Some(1_700_000_000);
    let public = history_view(&graph, &[], &Views::builtin(), &ViewId::public());
    assert_eq!(sources(&public), ["push"]);
    assert_eq!(public.entries[0].author, None);
    assert_eq!(public.entries[0].occurred_at_unix, None);
    graph.commits[0].occurred_at_unix = Some(1_800_000_000);
    assert_eq!(
        history_view(&graph, &[], &Views::builtin(), &ViewId::public()),
        public
    );
}

#[test]
fn history_folded_in_steps_matches_history_folded_at_once() {
    let commits = vec![
        commit(
            "first",
            vec![
                file("/doc", ZoneId::public(), None, Some("doc")),
                file("/secret", ZoneId::private(), None, Some("secret")),
            ],
        ),
        commit(
            "second",
            vec![file("/doc", ZoneId::public(), Some("doc"), Some("doc two"))],
        ),
        commit(
            "third",
            vec![
                file("/secret", ZoneId::public(), Some("secret"), Some("shared")),
                file(
                    "/doc",
                    ZoneId::private(),
                    Some("doc two"),
                    Some("doc three"),
                ),
            ],
        ),
        commit(
            "fourth",
            vec![file("/new", ZoneId::public(), None, Some("new"))],
        ),
    ];
    let include = views_change(
        "include",
        Some("third"),
        agent_views(&["agent"]),
        agent_views(&["agent", "public"]),
        Vec::new(),
    );
    let sets = vec![
        visibility(
            "hide",
            Some("second"),
            Some("third"),
            "/doc",
            ZoneId::private(),
            Some("doc three"),
        ),
        include,
        visibility(
            "show",
            Some("fourth"),
            None,
            "/doc",
            ZoneId::public(),
            Some("doc three"),
        ),
    ];
    let whole = graph(commits.clone());
    let folded_commits = 2;
    let first = graph(commits[..folded_commits].to_vec());
    let rest = graph(commits[folded_commits..].to_vec());
    assert!(projection_delta_appends(
        Some("second"),
        &rest.commits,
        &sets
    ));
    assert!(!projection_delta_appends(
        Some("first"),
        &rest.commits,
        &sets
    ));

    let current = agent_views(&["agent", "public"]);
    for view_key in [ViewId::private(), ViewId::public(), agent()] {
        let at_once = project_graph(&whole, &sets, &current, &view_key);
        let start = ProjectionCursor::start(agent_views(&["agent"]));
        let prefix = project_graph_after(&start, &LabelledTree::default(), &first, &[], &view_key);
        let cursor = start.advanced(&prefix, &first, &[]);
        let mut labelled = LabelledTree::default();
        labelled.fold(&first, &[]);
        let suffix = project_graph_after(&cursor, &labelled, &rest, &sets, &view_key);
        assert_eq!(
            [prefix.commits.clone(), suffix.commits.clone()].concat(),
            at_once.commits
        );
        assert_eq!(cursor.advanced(&suffix, &rest, &sets).views, current);

        let expected = history_view_from_projection(at_once, &whole, &sets, &current, &view_key);
        assert!(
            expected
                .entries
                .iter()
                .any(|entry| entry.kind == HistoryEntryKind::ViewsChange)
        );
        let mut history = HistoryCursor::start("owner/repo", &view_key);
        let mut tree = BTreeMap::new();
        prefix.apply_to(&mut tree);
        let mut entries = history_entries_after(
            &mut history,
            BTreeMap::new(),
            prefix,
            &first,
            &[],
            &current,
            &view_key,
        );
        entries.extend(history_entries_after(
            &mut history,
            tree,
            suffix,
            &rest,
            &sets,
            &current,
            &view_key,
        ));
        entries.reverse();
        assert_eq!(entries, expected.entries);
        assert_eq!(history.generation, expected.generation);
        assert_eq!(
            history.last_entry_id.as_deref(),
            expected.entries.first().map(|entry| entry.id.as_str())
        );
    }
}

fn agent() -> ViewId {
    ViewId::parse("agent").unwrap()
}

fn agent_views(zones: &[&str]) -> Views {
    let mut definitions = Views::builtin().iter().cloned().collect::<Vec<_>>();
    definitions.push(ViewDefinition {
        id: agent(),
        name: "Agent".into(),
        zones: ViewZones::Some(zones.iter().map(|id| ZoneId::parse(id).unwrap()).collect()),
        readers: ViewReaders::Assigned,
    });
    Views::new(
        ["public", "agent", "private"]
            .map(|id| ZoneId::parse(id).unwrap())
            .to_vec(),
        definitions,
    )
    .unwrap()
}

fn views_change(
    id: &str,
    anchor: Option<&str>,
    before: Views,
    after: Views,
    changes: Vec<VisibilityChange>,
) -> VisibilityChangeSet {
    let mut set = VisibilityChangeSet::new(
        id.into(),
        anchor.map(str::to_string),
        None,
        "maintainer".into(),
        changes,
        Some(ViewsTransition { before, after }),
    )
    .unwrap();
    set.occurred_at_unix = Some(1_700_000_000);
    set
}

fn include_public_history() -> (SourceGraph, Vec<VisibilityChangeSet>) {
    let graph = graph(vec![
        commit(
            "base",
            vec![
                file("/README.md", ZoneId::public(), None, Some("readme")),
                file("/secret", ZoneId::private(), None, Some("secret")),
            ],
        ),
        commit(
            "later",
            vec![file("/docs.md", ZoneId::public(), None, Some("docs"))],
        ),
    ]);
    let sets = vec![views_change(
        "include",
        Some("base"),
        agent_views(&["agent"]),
        agent_views(&["agent", "public"]),
        vec![VisibilityChange {
            path: path("/secret"),
            old_label: ZoneId::private(),
            new_label: ZoneId::parse("agent").unwrap(),
            current_content: Some(blob("secret")),
        }],
    )];
    (graph, sets)
}

#[test]
fn a_views_change_is_one_entry_listing_the_paths_that_entered_the_view() {
    let (graph, sets) = include_public_history();
    let current = agent_views(&["agent", "public"]);
    let history = history_view(&graph, &sets, &current, &agent());
    assert_eq!(sources(&history), ["later", "include"]);
    let entry = &history.entries[1];
    assert_eq!(entry.kind, HistoryEntryKind::ViewsChange);
    assert_eq!(entry.message, "Updated views and 1 label");
    assert_eq!(entry.views, sets[0].views);
    assert_eq!(
        entry.visibility_summary(&current, &agent()),
        HistoryVisibilitySummary {
            entered: 2,
            left: 0
        }
    );
    assert_eq!(entry.author, None);
    assert_eq!(entry.occurred_at_unix, None);
    let entered = entry
        .visibility_changes
        .iter()
        .map(|change| {
            (
                change.path.as_str(),
                change.old_label.as_str(),
                change.new_label.as_str(),
                change.file.as_ref().map(|file| file.kind),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        entered,
        [
            ("/secret", "private", "agent", Some(FileChangeKind::Added)),
            (
                "/README.md",
                "public",
                "public",
                Some(FileChangeKind::Added)
            ),
        ]
    );
}
