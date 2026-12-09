use crate::support::{private, private_zone, public, public_zone};
use scope_domain::views::{Views, ZoneId};
use scope_domain::{
    content::SourceBlob,
    policy::ScopePath,
    projection::LogicalCommitOrigin,
    projection::{FileChange, LogicalCommit, SourceGraph, project_graph},
};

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
