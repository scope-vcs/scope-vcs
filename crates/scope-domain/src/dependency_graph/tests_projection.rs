use super::test_helpers::{EdgeSpec, graph as graph_with};
use super::*;
use crate::{
    dependency_analysis::DependencyCheckStatus,
    repo_config::{RepoConfig, fixtures::zoned_config},
    views::fixtures::view,
};
use DependencyEdgeKind::{Import, TypeImport};
use DependencyEdgePrecision::{Confirmed, Heuristic};

fn config() -> RepoConfig {
    zoned_config(
        &["public", "partner-sdk", "internal"],
        &[("partners", &["public", "partner-sdk"])],
        "public",
        &[
            ("/internal/**", "internal"),
            ("/partners/**", "partner-sdk"),
        ],
    )
}

fn graph(edges: &[EdgeSpec<'_>]) -> DependencyGraph {
    graph_with(&[], edges)
}

fn divergence(
    view_id: &str,
    source: &str,
    full: Option<&str>,
    projected: Option<&str>,
) -> DivergentResolution {
    DivergentResolution {
        view_id: view(view_id),
        source_path: source.into(),
        full_target: full.map(String::from),
        projected_target: projected.map(String::from),
        edge_kind: Import,
    }
}

fn unresolved(view_id: &str, source: &str, full: &str) -> DivergentResolution {
    divergence(view_id, source, Some(full), None)
}

#[test]
fn an_identical_projection_has_no_divergent_resolutions() {
    let edges = [
        ("src/app.ts", "src/lib/util.ts", Import, Confirmed),
        ("src/app.ts", "src/types.ts", TypeImport, Confirmed),
        (".scope/RULES.md", "src/app.ts", Import, Confirmed),
    ];
    let full = graph(&edges);
    let projected = graph(&[
        edges[0],
        edges[1],
        edges[2],
        ("src/app.ts", "src/guess.ts", Import, Heuristic),
    ]);
    assert_eq!(
        compare_view_projection(&full, &projected, &config(), &view("public")).unwrap(),
        []
    );
}

#[test]
fn an_alias_that_only_resolves_through_a_hidden_config_breaks_in_the_narrower_view() {
    let full = graph(&[
        ("src/app.ts", "src/lib/util.ts", Import, Confirmed),
        (
            "internal/tsconfig.json",
            "src/lib/util.ts",
            Import,
            Confirmed,
        ),
        (".scope/RULES.md", "src/app.ts", Import, Confirmed),
    ]);
    let projected = graph(&[]);
    assert_eq!(
        compare_view_projection(&full, &projected, &config(), &view("public")).unwrap(),
        [
            unresolved("public", ".scope/RULES.md", "src/app.ts"),
            unresolved("public", "src/app.ts", "src/lib/util.ts"),
        ]
    );
}

#[test]
fn projections_are_compared_only_against_a_full_graph_of_the_same_commit() {
    let full = graph(&[("src/app.ts", "src/lib/util.ts", Import, Confirmed)]);
    let projected = graph(&[]);
    let mut older = graph(&[]);
    older.commit_oid = "previous".into();
    let compare = |full: Option<&DependencyGraph>, projected: Option<&DependencyGraph>, status| {
        compare_matching_view_projection(full, projected, status, &config(), &view("public"))
            .unwrap()
    };
    let ready = DependencyCheckStatus::Ready;
    assert_eq!(
        compare(Some(&full), Some(&projected), ready),
        Some(vec![unresolved("public", "src/app.ts", "src/lib/util.ts")])
    );
    assert_eq!(compare(Some(&full), Some(&older), ready), None);
    let mut fallback = graph(&[]);
    fallback.extractor_versions = ExtractorVersions::polyglot_default();
    assert_eq!(compare(Some(&full), Some(&fallback), ready), None);
    assert_eq!(compare(None, Some(&projected), ready), None);
    assert_eq!(compare(Some(&full), None, ready), None);
    for status in [
        DependencyCheckStatus::Pending,
        DependencyCheckStatus::Updating,
        DependencyCheckStatus::Failed,
    ] {
        assert_eq!(
            compare(Some(&full), Some(&projected), status),
            None,
            "{status:?}"
        );
    }
}

#[test]
fn a_hidden_target_is_a_view_crossing_and_never_named_as_a_divergence() {
    let full = graph(&[
        ("src/app.ts", "internal/secret.ts", Import, Confirmed),
        ("src/app.ts", "partners/deal.ts", Import, Confirmed),
        ("internal/tool.ts", "src/app.ts", Import, Confirmed),
    ]);
    let projected = graph(&[("src/app.ts", "src/secret.js", Import, Confirmed)]);
    let divergences =
        compare_view_projection(&full, &projected, &config(), &view("public")).unwrap();
    assert_eq!(
        divergences,
        [divergence(
            "public",
            "src/app.ts",
            None,
            Some("src/secret.js")
        )]
    );
    assert_eq!(
        compare_view_projection(&full, &graph(&[]), &config(), &view("partners")).unwrap(),
        [unresolved("partners", "src/app.ts", "partners/deal.ts")]
    );
}
