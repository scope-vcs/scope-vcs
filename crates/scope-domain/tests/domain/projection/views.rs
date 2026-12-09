use super::*;
use scope_domain::views::ViewsTransition;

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
