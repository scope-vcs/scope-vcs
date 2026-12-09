use super::*;

#[test]
fn public_projection_keeps_historical_rules_changes() {
    let graph = graph(vec![commit(
        "rv1",
        "add rules",
        added("/.scope/RULES.md", public_zone(), ""),
    )]);

    let projection = project_graph(&graph, &[], &Views::builtin(), &public());

    assert_eq!(projection.visible_paths(), vec!["/.scope/RULES.md"]);
}
