use super::*;
use crate::{
    dependency_analysis::{DEPENDENCY_ANALYZER_VERSION, DependencyAnalysisError},
    repo_config::RepoConfig,
    views::ViewId,
};
use DependencyEdgeKind::{Import, TypeImport};
use DependencyEdgePrecision::{Confirmed, Heuristic};

fn config() -> RepoConfig {
    RepoConfig::parse_json(
        br#"{
            "kind": "scope.repo-config",
            "version": 4,
            "views": [
                {"id":"maintainer","name":"Maintainers","includes":"all","readers":"assigned"},
                {"id":"public","name":"Public","includes":[],"readers":"anyone"},
                {"id":"partners","name":"Partners","includes":["public"],"readers":"assigned"}
            ],
            "files": {
                "default": "public",
                "rules": [
                    {"path":"/internal/**","view":"maintainer"},
                    {"path":"/partners/**","view":"partners"}
                ]
            }
        }"#,
    )
    .unwrap()
}

fn view(id: &str) -> ViewId {
    ViewId::parse(id).unwrap()
}

fn graph(edges: &[(&str, &str, DependencyEdgeKind, DependencyEdgePrecision)]) -> DependencyGraph {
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
fn an_import_that_resolves_to_a_different_visible_file_is_redirected() {
    let full = graph(&[
        ("src/app.ts", "src/lib/util.ts", Import, Confirmed),
        ("src/app.ts", "src/lib/util.ts", TypeImport, Confirmed),
        ("src/app.ts", "src/types.ts", TypeImport, Confirmed),
    ]);
    let projected = graph(&[
        ("src/app.ts", "src/vendor/util.ts", Import, Confirmed),
        ("src/app.ts", "src/lib/util.ts", TypeImport, Confirmed),
        ("src/app.ts", "src/types.ts", TypeImport, Confirmed),
        ("src/other.ts", "src/types.ts", Import, Confirmed),
    ]);
    assert_eq!(
        compare_view_projection(&full, &projected, &config(), &view("partners")).unwrap(),
        [
            divergence(
                "partners",
                "src/app.ts",
                Some("src/lib/util.ts"),
                Some("src/vendor/util.ts"),
                Import,
            ),
            divergence(
                "partners",
                "src/other.ts",
                None,
                Some("src/types.ts"),
                Import
            ),
        ]
    );
}

#[test]
fn several_changed_imports_from_one_source_are_reported_without_invented_pairings() {
    let full = graph(&[
        ("src/app.ts", "src/a/one.ts", Import, Confirmed),
        ("src/app.ts", "src/a/two.ts", Import, Confirmed),
        ("src/app.ts", "src/types.ts", TypeImport, Confirmed),
    ]);
    let projected = graph(&[
        ("src/app.ts", "src/b/one.ts", Import, Confirmed),
        ("src/app.ts", "src/b/two.ts", Import, Confirmed),
        ("src/app.ts", "src/types.ts", TypeImport, Confirmed),
    ]);
    assert_eq!(
        compare_view_projection(&full, &projected, &config(), &view("public")).unwrap(),
        [
            divergence("public", "src/app.ts", None, Some("src/b/one.ts"), Import),
            divergence("public", "src/app.ts", None, Some("src/b/two.ts"), Import),
            divergence("public", "src/app.ts", Some("src/a/one.ts"), None, Import),
            divergence("public", "src/app.ts", Some("src/a/two.ts"), None, Import),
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
        compare_matching_view_projection(full, projected, &config(), &view("public")).unwrap()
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
    assert_eq!(compare(None, Some(&projected)), None);
    assert_eq!(compare(Some(&full), None), None);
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

#[test]
fn comparing_against_an_unknown_view_is_rejected() {
    let full = graph(&[]);
    assert_eq!(
        compare_view_projection(&full, &full, &config(), &view("auditors")),
        Err(DependencyAnalysisError::UnknownView(view("auditors")))
    );
}

#[test]
fn blob_extraction_entries_are_keyed_only_by_content_and_extractor() {
    let entry = BlobExtractionEntry {
        blob_oid: "b".repeat(40),
        extractor_version: DEPENDENCY_ANALYZER_VERSION.into(),
        payload: serde_json::json!({"imports": ["./util"]}),
    };
    let encoded = serde_json::to_value(&entry).unwrap();
    assert_eq!(
        encoded
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["blob_oid", "extractor_version", "payload"]
    );
    assert_eq!(
        serde_json::from_value::<BlobExtractionEntry>(encoded).unwrap(),
        entry
    );
}
