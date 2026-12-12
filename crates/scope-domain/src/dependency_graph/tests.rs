use super::test_helpers::{edge, file, graph, graph_of, package_edge};
use super::*;
use crate::{
    dependency_analysis::{
        AnalyzerOutput, DEPENDENCY_ANALYZER_VERSION, DependencyCrossingSeverity, DependencyEdge,
        ViewManifestFile, evaluate_dependency_analysis, view_manifest_entries,
    },
    policy::ScopePath,
    repo_config::fixtures::zoned_config,
    views::fixtures::{view, zone},
};
use DependencyEdgeKind::{Import, Require, TypeImport};
use DependencyEdgePrecision::{Confirmed, Heuristic};

type Corruption = (fn(&mut DependencyGraph), DependencyGraphError);

fn analysis(edges: &[(&str, &str, DependencyEdgeKind)]) -> StoredDependencyAnalysis {
    StoredDependencyAnalysis::from_output(
        "a".repeat(40),
        AnalyzerOutput {
            analyzer_version: DEPENDENCY_ANALYZER_VERSION.into(),
            analyzed_files: vec![
                "public/a.ts".into(),
                "public/b.js".into(),
                "partners/c.ts".into(),
                "contractors/d.ts".into(),
            ],
            unsupported_files: vec!["public/e.rs".into()],
            edges: edges
                .iter()
                .map(|(source, target, kind)| DependencyEdge {
                    source_path: (*source).into(),
                    target_path: (*target).into(),
                    kind: *kind,
                })
                .collect(),
            gaps: vec![
                DependencyGap {
                    path: ".".into(),
                    reason: "inventory incomplete".into(),
                },
                DependencyGap {
                    path: "public/b.js".into(),
                    reason: "unresolved specifier".into(),
                },
                DependencyGap {
                    path: "partners/c.ts".into(),
                    reason: "parse error".into(),
                },
            ],
            discovered_roots: Vec::new(),
        },
    )
    .unwrap()
}

fn keys(
    neighbors: &[DependencyNeighbor],
) -> Vec<(&str, DependencyEdgeKind, DependencyEdgePrecision)> {
    neighbors
        .iter()
        .map(|neighbor| {
            (
                neighbor.key.as_str(),
                neighbor.edge_kind,
                neighbor.precision,
            )
        })
        .collect()
}

#[test]
fn builds_sorted_nodes_and_matching_forward_and_reverse_adjacency() {
    use DependencyNodeCoverage::{Analyzed, Package, Unsupported};
    use DependencyNodeKind as Kind;
    let typed = DependencyGraphNodeInput {
        language: Some("typescript".into()),
        ..file("src/a.ts", Analyzed)
    };
    let graph = graph_of(
        vec![file("src/a.ts", Unsupported), typed],
        vec![
            edge("src/a.ts", "src/b.ts", Import, Heuristic),
            edge("src/a.ts", "src/b.ts", Import, Confirmed),
            edge("src/a.ts", "src/b.ts", TypeImport, Heuristic),
            package_edge("src/b.ts", "react"),
        ],
    );

    graph.validate().unwrap();
    assert_eq!(
        graph
            .nodes
            .iter()
            .map(|node| (node.id, node.kind, node.key.as_str(), node.coverage))
            .collect::<Vec<_>>(),
        vec![
            (0, Kind::File, "src/a.ts", Analyzed),
            (1, Kind::File, "src/b.ts", Unsupported),
            (2, Kind::Package, "react", Package),
        ]
    );
    assert_eq!(graph.nodes[0].language.as_deref(), Some("typescript"));
    assert_eq!(
        keys(&graph.direct_dependencies("src/a.ts").unwrap()),
        vec![
            ("src/b.ts", Import, Confirmed),
            ("src/b.ts", TypeImport, Heuristic)
        ]
    );
    assert_eq!(
        keys(&graph.direct_dependents("src/b.ts").unwrap()),
        vec![
            ("src/a.ts", Import, Confirmed),
            ("src/a.ts", TypeImport, Heuristic)
        ]
    );
    assert_eq!(
        keys(&graph.direct_dependencies("src/b.ts").unwrap()),
        vec![("react", Import, Confirmed)]
    );
    assert_eq!(graph.node_index(DependencyNodeKind::File, "react"), None);
    assert_eq!(graph.direct_dependents("react"), None);
}

#[test]
fn decoding_rejects_graphs_whose_adjacency_does_not_fit_the_node_table() {
    let graph = DependencyGraph::from_analysis(&analysis(&[
        ("public/a.ts", "public/b.js", Import),
        ("public/b.js", "partners/c.ts", Require),
    ]));
    assert_eq!(
        DependencyGraph::from_bytes(&graph.to_bytes().unwrap()).unwrap(),
        graph
    );

    let corruptions: [Corruption; 6] = [
        (
            |graph| graph.forward_offsets.truncate(1),
            DependencyGraphError::Offsets("forward"),
        ),
        (
            |graph| graph.reverse_offsets[1] = 9,
            DependencyGraphError::Offsets("reverse"),
        ),
        (
            |graph| graph.forward_targets[0] = 99,
            DependencyGraphError::TargetOutOfBounds("forward"),
        ),
        (
            |graph| graph.reverse_kinds.clear(),
            DependencyGraphError::ColumnLengths("reverse"),
        ),
        (
            |graph| graph.nodes.swap(0, 1),
            DependencyGraphError::NodeOrder,
        ),
        (
            |graph| {
                graph.forward_targets.push(0);
                graph.forward_kinds.push(Import);
                graph.forward_precisions.push(Confirmed);
                if let Some(last) = graph.forward_offsets.last_mut() {
                    *last += 1;
                }
            },
            DependencyGraphError::EdgeCountMismatch,
        ),
    ];
    for (corrupt, expected) in corruptions {
        let mut corrupted = graph.clone();
        corrupt(&mut corrupted);
        assert_eq!(
            DependencyGraph::from_bytes(&corrupted.to_bytes().unwrap()),
            Err(expected)
        );
    }
}

#[test]
fn blast_radius_walks_dependents_by_depth_through_cycles_and_reports_truncation() {
    let graph = graph(
        &[],
        &[
            ("b.ts", "a.ts", Import, Heuristic),
            ("c.ts", "a.ts", Import, Confirmed),
            ("d.ts", "b.ts", Import, Confirmed),
            ("d.ts", "c.ts", Import, Confirmed),
            ("e.ts", "b.ts", Import, Confirmed),
            ("a.ts", "e.ts", Import, Confirmed),
            ("f.ts", "e.ts", Import, Confirmed),
        ],
    );
    fn entries(radius: &BlastRadius) -> Vec<(&str, usize, DependencyEdgePrecision)> {
        radius
            .entries
            .iter()
            .map(|entry| (entry.key.as_str(), entry.depth, entry.via_precision))
            .collect()
    }

    let full = graph.blast_radius("a.ts", 10, 100).unwrap();
    assert_eq!(
        entries(&full),
        vec![
            ("b.ts", 1, Heuristic),
            ("c.ts", 1, Confirmed),
            ("d.ts", 2, Confirmed),
            ("e.ts", 2, Heuristic),
            ("f.ts", 3, Heuristic),
        ]
    );
    assert!(!full.truncated);
    assert_eq!(full.total_visited, 5);

    let shallow = graph.blast_radius("a.ts", 1, 100).unwrap();
    assert_eq!(
        entries(&shallow),
        vec![("b.ts", 1, Heuristic), ("c.ts", 1, Confirmed)]
    );
    assert!(!shallow.truncated);

    let capped = graph.blast_radius("a.ts", 10, 3).unwrap();
    assert_eq!(
        entries(&capped),
        vec![
            ("b.ts", 1, Heuristic),
            ("c.ts", 1, Confirmed),
            ("d.ts", 2, Confirmed)
        ]
    );
    assert!(capped.truncated);
    assert_eq!(capped.total_visited, 5);
    assert_eq!(capped.max_depth, 10);
}

#[test]
fn view_closure_matrix_agrees_with_the_dependency_report_for_confirmed_file_edges() {
    let config = zoned_config(
        &["public", "partners", "contractors", "private"],
        &[
            ("partners", &["public", "partners"]),
            ("contractors", &["public", "contractors"]),
        ],
        "public",
        &[
            ("/partners/**", "partners"),
            ("/contractors/**", "contractors"),
        ],
    );
    let analysis = analysis(&[
        ("public/a.ts", "partners/c.ts", Import),
        ("public/a.ts", "partners/c.ts", TypeImport),
        ("public/b.js", "partners/c.ts", Require),
        ("partners/c.ts", "contractors/d.ts", Import),
        ("partners/c.ts", "public/a.ts", Import),
        (".scope/RULES.md", "public/a.ts", Import),
    ]);
    let base = DependencyGraph::from_analysis(&analysis);
    let graph = DependencyGraph::from_parts(
        base.commit_oid.as_str(),
        base.extractor_versions.clone(),
        base.nodes
            .into_iter()
            .map(|node| DependencyGraphNodeInput {
                kind: node.kind,
                key: node.key,
                language: node.language,
                coverage: node.coverage,
            })
            .collect(),
        analysis
            .edges
            .iter()
            .map(|found| {
                edge(
                    &found.source_path,
                    &found.target_path,
                    found.kind,
                    Confirmed,
                )
            })
            .chain([
                edge("contractors/d.ts", "partners/c.ts", Import, Heuristic),
                package_edge("public/a.ts", "react"),
            ])
            .collect(),
        analysis.gaps.clone(),
    );

    let matrix = graph.view_closure_matrix(&config, 1).unwrap();
    let report = evaluate_dependency_analysis(&analysis, &config).unwrap();

    assert_eq!(
        matrix
            .views
            .iter()
            .map(|column| (
                column.id.as_str(),
                column.anyone,
                column.file_count,
                column.broken_edge_count,
            ))
            .collect::<Vec<_>>(),
        vec![
            ("public", true, 4, 2),
            ("maintainer", false, 6, 0),
            ("partners", false, 5, 1),
            ("contractors", false, 5, 2)
        ]
    );
    assert_eq!(matrix.analyzed_file_count, report.analyzed_file_count);
    assert_eq!(
        matrix.unsupported_file_count,
        report.unsupported_files.len()
    );
    assert_eq!(
        matrix.languages,
        vec!["javascript".to_string(), "typescript".to_string()]
    );
    assert_eq!(matrix.gaps, report.gaps);
    assert_eq!(matrix.cells.len(), 16);
    assert_eq!(matrix.total_confirmed_edges, 5);
    assert_eq!(matrix.total_crossings, report.findings.len());
    let cell = |source: &str, target: &str| {
        matrix
            .cells
            .iter()
            .find(|cell| cell.source_label == zone(source) && cell.target_label == zone(target))
            .unwrap()
    };
    let public_to_partners = cell("public", "partners");
    assert_eq!(public_to_partners.edge_count, 2);
    assert_eq!(
        public_to_partners.exposed_views,
        vec![view("public"), view("contractors")]
    );
    assert_eq!(
        public_to_partners.severity,
        Some(DependencyCrossingSeverity::Anyone)
    );
    assert_eq!(
        public_to_partners.sample_edges,
        report.findings[..1].to_vec()
    );
    let partners_to_contractors = cell("partners", "contractors");
    assert_eq!(
        partners_to_contractors.severity,
        Some(DependencyCrossingSeverity::Assigned)
    );
    assert_eq!(
        partners_to_contractors.exposed_views,
        vec![view("partners")]
    );
    let public_to_public = cell("public", "public");
    assert_eq!(public_to_public.edge_count, 1);
    assert!(!public_to_public.crossing);
    let partners_to_public = cell("partners", "public");
    assert_eq!(partners_to_public.edge_count, 1);
    assert!(!partners_to_public.crossing);
    assert_eq!(partners_to_public.severity, None);
    assert!(partners_to_public.exposed_views.is_empty());
    assert_eq!(cell("contractors", "partners").edge_count, 0);
}

#[test]
fn view_manifest_entries_list_only_paths_the_view_shows() {
    let config = zoned_config(
        &["public", "private"],
        &[],
        "private",
        &[("/public/**", "public")],
    );
    let paths = ["/public/b.ts", "/private/secret.ts", "/public/a.ts"]
        .map(|path| ScopePath::parse(path).unwrap());
    let files = paths
        .iter()
        .zip(["2", "3", "1"])
        .map(|(path, git_oid)| ViewManifestFile {
            path,
            git_oid,
            git_file_mode: "100644",
        });
    let listed = |view_id: &str| {
        view_manifest_entries(&config, &view(view_id), files.clone())
            .into_iter()
            .map(|entry| (entry.path, entry.git_oid, entry.git_file_mode))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        listed("public"),
        [
            ("public/a.ts", "1", "100644"),
            ("public/b.ts", "2", "100644")
        ]
    );
    assert_eq!(
        listed("maintainer"),
        [
            ("private/secret.ts", "3", "100644"),
            ("public/a.ts", "1", "100644"),
            ("public/b.ts", "2", "100644")
        ]
    );
}

#[test]
fn unsupported_graph_requires_unsupported_files_without_analyzed_files_edges_or_gaps() {
    use DependencyNodeCoverage::{Analyzed, Unsupported};
    let readme = || file("README.md", Unsupported);
    assert!(graph_of(vec![readme()], Vec::new()).is_unsupported());
    assert!(!graph_of(Vec::new(), Vec::new()).is_unsupported());

    let rust = DependencyGraphNodeInput {
        language: Some("rust".into()),
        ..file("src/lib.rs", Analyzed)
    };
    assert!(!graph_of(vec![readme(), rust], Vec::new()).is_unsupported());

    let with_gap = DependencyGraph::from_parts(
        "head",
        ExtractorVersions::js_ts_default(),
        vec![readme()],
        Vec::new(),
        vec![DependencyGap {
            path: ".".into(),
            reason: "failed".into(),
        }],
    );
    assert!(!with_gap.is_unsupported());
}
