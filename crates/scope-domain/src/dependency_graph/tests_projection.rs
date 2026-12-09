use super::*;
use crate::{dependency_analysis::DependencyCheckStatus, repo_config::RepoConfig, views::ViewId};
use DependencyEdgeKind::{Import, TypeImport};
use DependencyEdgePrecision::{Confirmed, Heuristic};

pub(super) fn config() -> RepoConfig {
    RepoConfig::parse_json(
        br#"{
            "kind": "scope.repo-config",
            "version": 5,
            "zones": ["public","partner-sdk","internal"],
            "views": [
                {"id":"maintainer","name":"Maintainers","zones":"all","readers":"assigned"},
                {"id":"public","name":"Public","zones":["public"],"readers":"anyone"},
                {"id":"partners","name":"Partners","zones":["public","partner-sdk"],"readers":"assigned"}
            ],
            "files": {
                "default": "public",
                "rules": [
                    {"path":"/internal/**","zone":"internal"},
                    {"path":"/partners/**","zone":"partner-sdk"}
                ]
            }
        }"#,
    )
    .unwrap()
}

pub(super) fn view(id: &str) -> ViewId {
    ViewId::parse(id).unwrap()
}

pub(super) fn graph(
    edges: &[(&str, &str, DependencyEdgeKind, DependencyEdgePrecision)],
) -> DependencyGraph {
    DependencyGraph::from_parts(
        "head",
        ExtractorVersions::js_ts_default(),
        Vec::new(),
        edges
            .iter()
            .map(
                |(source, target, kind, precision)| DependencyGraphEdgeInput {
                    source_kind: DependencyNodeKind::File,
                    source_key: (*source).into(),
                    target_kind: DependencyNodeKind::File,
                    target_key: (*target).into(),
                    kind: *kind,
                    precision: *precision,
                },
            )
            .collect(),
        Vec::new(),
    )
}

fn divergence(
    view_id: &str,
    source: &str,
    full: Option<&str>,
    projected: Option<&str>,
    kind: DependencyEdgeKind,
) -> DivergentResolution {
    DivergentResolution {
        view_id: view(view_id),
        source_path: source.into(),
        full_target: full.map(String::from),
        projected_target: projected.map(String::from),
        edge_kind: kind,
    }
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
            divergence(
                "public",
                ".scope/RULES.md",
                Some("src/app.ts"),
                None,
                Import
            ),
            divergence(
                "public",
                "src/app.ts",
                Some("src/lib/util.ts"),
                None,
                Import
            ),
        ]
    );
}

#[test]
fn projections_are_compared_only_against_a_full_graph_of_the_same_commit() {
    let full = graph(&[("src/app.ts", "src/lib/util.ts", Import, Confirmed)]);
    let projected = graph(&[]);
    let mut older = graph(&[]);
    older.commit_oid = "previous".into();
    let compare = |full: Option<&DependencyGraph>, projected: Option<&DependencyGraph>| {
        compare_matching_view_projection(
            full,
            projected,
            DependencyCheckStatus::Ready,
            &config(),
            &view("public"),
        )
        .unwrap()
    };
    assert_eq!(
        compare(Some(&full), Some(&projected)),
        Some(vec![divergence(
            "public",
            "src/app.ts",
            Some("src/lib/util.ts"),
            None,
            Import
        )])
    );
    assert_eq!(compare(Some(&full), Some(&older)), None);
    let mut fallback = graph(&[]);
    fallback.extractor_versions = ExtractorVersions::polyglot_default();
    assert_eq!(compare(Some(&full), Some(&fallback)), None);
    assert_eq!(compare(None, Some(&projected)), None);
    assert_eq!(compare(Some(&full), None), None);
    for status in [
        DependencyCheckStatus::Pending,
        DependencyCheckStatus::Updating,
        DependencyCheckStatus::Failed,
    ] {
        assert_eq!(
            compare_matching_view_projection(
                Some(&full),
                Some(&projected),
                status,
                &config(),
                &view("public"),
            )
            .unwrap(),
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
            Some("src/secret.js"),
            Import
        )]
    );
    assert_eq!(
        compare_view_projection(&full, &graph(&[]), &config(), &view("partners")).unwrap(),
        [divergence(
            "partners",
            "src/app.ts",
            Some("partners/deal.ts"),
            None,
            Import
        )]
    );
}
