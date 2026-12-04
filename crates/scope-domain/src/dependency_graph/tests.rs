use super::*;
use crate::{
    dependency_analysis::{
        AnalyzerOutput, DEPENDENCY_ANALYZER_VERSION, DependencyCrossingSeverity, DependencyEdge,
        ViewManifestEntry, ViewManifestFile, evaluate_dependency_analysis, full_view_manifest_hash,
        view_manifest_entries, view_manifest_hash,
    },
    policy::ScopePath,
    repo_config::RepoConfig,
    views::{ViewId, ZoneId},
};
use std::collections::BTreeMap;

type Corruption = (fn(&mut DependencyGraph), DependencyGraphError);

fn view(id: &str) -> ViewId {
    ViewId::parse(id).unwrap()
}

fn zone(id: &str) -> ZoneId {
    ZoneId::parse(id).unwrap()
}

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

fn file_edge(
    source: &str,
    target: &str,
    kind: DependencyEdgeKind,
    precision: DependencyEdgePrecision,
) -> DependencyGraphEdgeInput {
    DependencyGraphEdgeInput {
        source_kind: DependencyNodeKind::File,
        source_key: source.into(),
        target_kind: DependencyNodeKind::File,
        target_key: target.into(),
        kind,
        precision,
    }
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
    use DependencyEdgeKind::{Import, TypeImport};
    use DependencyEdgePrecision::{Confirmed, Heuristic};
    let graph = DependencyGraph::from_parts(
        "head",
        ExtractorVersions::js_ts_default(),
        vec![
            DependencyGraphNodeInput {
                kind: DependencyNodeKind::File,
                key: "src/a.ts".into(),
                language: None,
                coverage: DependencyNodeCoverage::Unsupported,
            },
            DependencyGraphNodeInput {
                kind: DependencyNodeKind::File,
                key: "src/a.ts".into(),
                language: Some("typescript".into()),
                coverage: DependencyNodeCoverage::Analyzed,
            },
        ],
        vec![
            file_edge("src/a.ts", "src/b.ts", Import, Heuristic),
            file_edge("src/a.ts", "src/b.ts", Import, Confirmed),
            file_edge("src/a.ts", "src/b.ts", TypeImport, Heuristic),
            DependencyGraphEdgeInput {
                source_kind: DependencyNodeKind::File,
                source_key: "src/b.ts".into(),
                target_kind: DependencyNodeKind::Package,
                target_key: "react".into(),
                kind: Import,
                precision: Confirmed,
            },
        ],
        Vec::new(),
    );

    graph.validate().unwrap();
    assert_eq!(
        graph
            .nodes
            .iter()
            .map(|node| (node.id, node.kind, node.key.as_str(), node.coverage))
            .collect::<Vec<_>>(),
        vec![
            (
                0,
                DependencyNodeKind::File,
                "src/a.ts",
                DependencyNodeCoverage::Analyzed
            ),
            (
                1,
                DependencyNodeKind::File,
                "src/b.ts",
                DependencyNodeCoverage::Unsupported
            ),
            (
                2,
                DependencyNodeKind::Package,
                "react",
                DependencyNodeCoverage::Package
            ),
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
        ("public/a.ts", "public/b.js", DependencyEdgeKind::Import),
        ("public/b.js", "partners/c.ts", DependencyEdgeKind::Require),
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
                graph.forward_kinds.push(DependencyEdgeKind::Import);
                graph
                    .forward_precisions
                    .push(DependencyEdgePrecision::Confirmed);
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
    use DependencyEdgeKind::Import;
    use DependencyEdgePrecision::{Confirmed, Heuristic};
    let graph = DependencyGraph::from_parts(
        "head",
        ExtractorVersions::js_ts_default(),
        Vec::new(),
        vec![
            file_edge("b.ts", "a.ts", Import, Heuristic),
            file_edge("c.ts", "a.ts", Import, Confirmed),
            file_edge("d.ts", "b.ts", Import, Confirmed),
            file_edge("d.ts", "c.ts", Import, Confirmed),
            file_edge("e.ts", "b.ts", Import, Confirmed),
            file_edge("a.ts", "e.ts", Import, Confirmed),
            file_edge("f.ts", "e.ts", Import, Confirmed),
        ],
        Vec::new(),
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
fn blast_radius_walks_through_packages_but_counts_only_files() {
    use DependencyEdgeKind::{Import, PackageMember};
    use DependencyEdgePrecision::Confirmed;
    use DependencyNodeKind::{File, Package};
    let link = |source: (DependencyNodeKind, &str), target: (DependencyNodeKind, &str), kind| {
        DependencyGraphEdgeInput {
            source_kind: source.0,
            source_key: source.1.into(),
            target_kind: target.0,
            target_key: target.1.into(),
            kind,
            precision: Confirmed,
        }
    };
    let graph = |edges| {
        DependencyGraph::from_parts(
            "head",
            ExtractorVersions::polyglot_default(),
            Vec::new(),
            edges,
            Vec::new(),
        )
    };
    let lonely = graph(vec![link(
        (Package, "go:lib"),
        (File, "lib/a.go"),
        PackageMember,
    )]);
    let radius = lonely.blast_radius("lib/a.go", 1, 100).unwrap();
    assert_eq!((radius.total_visited, radius.entries.len()), (0, 0));

    let imported = graph(vec![
        link((Package, "go:lib"), (File, "lib/a.go"), PackageMember),
        link((File, "cmd/main.go"), (Package, "go:lib"), Import),
    ]);
    let radius = imported.blast_radius("lib/a.go", 1, 100).unwrap();
    assert_eq!(radius.total_visited, 1);
    assert_eq!(
        radius
            .entries
            .iter()
            .map(|entry| (entry.key.as_str(), entry.node_kind, entry.depth))
            .collect::<Vec<_>>(),
        [("cmd/main.go", File, 1)]
    );
    assert!(!radius.truncated);
}

#[test]
fn blast_radius_keeps_confirmed_precision_when_package_is_first_reached_heuristically() {
    use DependencyEdgeKind::{ConfigReference, Import, PackageMember};
    use DependencyEdgePrecision::{Confirmed, Heuristic};
    use DependencyNodeKind::{File, Package};
    let link = |source: (DependencyNodeKind, &str),
                target: (DependencyNodeKind, &str),
                kind,
                precision| DependencyGraphEdgeInput {
        source_kind: source.0,
        source_key: source.1.into(),
        target_kind: target.0,
        target_key: target.1.into(),
        kind,
        precision,
    };
    let graph = DependencyGraph::from_parts(
        "head",
        ExtractorVersions::polyglot_default(),
        Vec::new(),
        vec![
            link(
                (File, "pkg/a_confirmed.go"),
                (File, "pkg/target.go"),
                Import,
                Confirmed,
            ),
            link(
                (File, "pkg/z_heuristic.go"),
                (File, "pkg/target.go"),
                ConfigReference,
                Heuristic,
            ),
            link(
                (Package, "go:shared"),
                (File, "pkg/a_confirmed.go"),
                PackageMember,
                Confirmed,
            ),
            link(
                (Package, "go:shared"),
                (File, "pkg/z_heuristic.go"),
                PackageMember,
                Confirmed,
            ),
            link(
                (File, "cmd/main.go"),
                (Package, "go:shared"),
                Import,
                Confirmed,
            ),
        ],
        Vec::new(),
    );

    let radius = graph.blast_radius("pkg/target.go", 4, 20).unwrap();
    let main = radius
        .entries
        .iter()
        .find(|entry| entry.key == "cmd/main.go")
        .unwrap();
    assert_eq!(main.depth, 2);
    assert_eq!(main.via_precision, Confirmed);
}

#[test]
fn file_map_reports_coverage_language_and_relevant_gaps() {
    let graph = DependencyGraph::from_analysis(&analysis(&[
        ("public/a.ts", "public/b.js", DependencyEdgeKind::Import),
        ("public/b.js", "public/e.rs", DependencyEdgeKind::Require),
    ]));

    let map = graph.file_map("public/b.js", 4, 50).unwrap();
    assert_eq!(map.coverage, DependencyNodeCoverage::Analyzed);
    assert_eq!(map.language.as_deref(), Some("javascript"));
    assert_eq!(
        map.direct_dependencies[0].coverage,
        DependencyNodeCoverage::Unsupported
    );
    assert_eq!(map.direct_dependents[0].key, "public/a.ts");
    assert_eq!(
        map.gaps
            .iter()
            .map(|gap| gap.path.as_str())
            .collect::<Vec<_>>(),
        vec![".", "public/b.js"]
    );
    assert_eq!(graph.file_map("public/e.rs", 4, 50).unwrap().language, None);
    assert_eq!(graph.file_map("missing.ts", 4, 50), None);
}

#[test]
fn view_closure_matrix_agrees_with_the_dependency_report_for_confirmed_file_edges() {
    let config = RepoConfig::parse_json(
        br#"{
            "kind": "scope.repo-config",
            "version": 5,
            "zones": ["public","partners","contractors","private"],
            "views": [
                {"id":"maintainer","name":"Maintainers","zones":"all","readers":"assigned"},
                {"id":"public","name":"Public","zones":["public"],"readers":"anyone"},
                {"id":"partners","name":"Partners","zones":["public","partners"],"readers":"assigned"},
                {"id":"contractors","name":"Contractors","zones":["public","contractors"],"readers":"assigned"}
            ],
            "files": {
                "default": "public",
                "rules": [
                    {"path":"/partners/**","zone":"partners"},
                    {"path":"/contractors/**","zone":"contractors"}
                ]
            }
        }"#,
    )
    .unwrap();
    let analysis = analysis(&[
        ("public/a.ts", "partners/c.ts", DependencyEdgeKind::Import),
        (
            "public/a.ts",
            "partners/c.ts",
            DependencyEdgeKind::TypeImport,
        ),
        ("public/b.js", "partners/c.ts", DependencyEdgeKind::Require),
        (
            "partners/c.ts",
            "contractors/d.ts",
            DependencyEdgeKind::Import,
        ),
        ("partners/c.ts", "public/a.ts", DependencyEdgeKind::Import),
        (".scope/RULES.md", "public/a.ts", DependencyEdgeKind::Import),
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
            .map(|edge| {
                file_edge(
                    &edge.source_path,
                    &edge.target_path,
                    edge.kind,
                    DependencyEdgePrecision::Confirmed,
                )
            })
            .chain([
                file_edge(
                    "contractors/d.ts",
                    "partners/c.ts",
                    DependencyEdgeKind::Import,
                    DependencyEdgePrecision::Heuristic,
                ),
                DependencyGraphEdgeInput {
                    source_kind: DependencyNodeKind::File,
                    source_key: "public/a.ts".into(),
                    target_kind: DependencyNodeKind::Package,
                    target_key: "react".into(),
                    kind: DependencyEdgeKind::Import,
                    precision: DependencyEdgePrecision::Confirmed,
                },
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
fn view_closure_matrix_includes_inherited_safe_flows_for_views_reading_both_sides() {
    let config = RepoConfig::parse_json(
        br#"{
            "kind": "scope.repo-config",
            "version": 5,
            "zones": ["public","partners","contractors","private"],
            "views": [
                {"id":"maintainer","name":"Maintainers","zones":"all","readers":"assigned"},
                {"id":"public","name":"Public","zones":["public"],"readers":"anyone"},
                {"id":"partners","name":"Partners","zones":["partners"],"readers":"assigned"},
                {"id":"contractors","name":"Contractors","zones":["public","partners","contractors"],"readers":"assigned"}
            ],
            "files": {
                "default": "public",
                "rules": [
                    {"path":"/partners/**","zone":"partners"},
                    {"path":"/contractors/**","zone":"contractors"}
                ]
            }
        }"#,
    )
    .unwrap();
    let graph = DependencyGraph::from_analysis(&analysis(&[(
        "public/a.ts",
        "partners/b.ts",
        DependencyEdgeKind::Import,
    )]));

    let matrix = graph.view_closure_matrix(&config, 4).unwrap();
    let column = |id: &str| {
        matrix
            .views
            .iter()
            .find(|column| column.id == view(id))
            .unwrap()
    };

    assert_eq!(column("public").broken_edge_count, 1);
    assert!(column("public").safe_flows.is_empty());
    assert_eq!(column("contractors").broken_edge_count, 0);
    assert_eq!(
        column("contractors").safe_flows,
        vec![ViewSafeFlow {
            target_label: zone("partners"),
            edge_count: 1,
        }]
    );
}

#[test]
fn view_closure_matrix_cells_cover_every_zone_and_shared_zones_flow_without_self_loops() {
    let config = RepoConfig::parse_json(
        br#"{
            "kind": "scope.repo-config",
            "version": 5,
            "zones": ["public","shared","partner-only","private"],
            "views": [
                {"id":"maintainer","name":"Maintainers","zones":"all","readers":"assigned"},
                {"id":"public","name":"Public","zones":["public"],"readers":"anyone"},
                {"id":"partners","name":"Partners","zones":["public","shared","partner-only"],"readers":"assigned"},
                {"id":"contractors","name":"Contractors","zones":["public","shared"],"readers":"assigned"}
            ],
            "files": {
                "default": "public",
                "rules": [
                    {"path":"/shared/**","zone":"shared"},
                    {"path":"/partner/**","zone":"partner-only"},
                    {"path":"/private/**","zone":"private"}
                ]
            }
        }"#,
    )
    .unwrap();
    let analysis = analysis(&[
        ("public/a.ts", "shared/x.ts", DependencyEdgeKind::Import),
        ("shared/x.ts", "shared/w.ts", DependencyEdgeKind::Import),
        ("partner/y.ts", "shared/x.ts", DependencyEdgeKind::Import),
        ("shared/x.ts", "partner/y.ts", DependencyEdgeKind::Import),
        ("shared/w.ts", "private/z.ts", DependencyEdgeKind::Import),
    ]);
    let graph = DependencyGraph::from_analysis(&analysis);

    let matrix = graph.view_closure_matrix(&config, 2).unwrap();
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
            ("public", true, 5, 1),
            ("maintainer", false, 9, 0),
            ("partners", false, 8, 1),
            ("contractors", false, 7, 2)
        ]
    );
    let safe_flows = |id: &str| {
        matrix
            .views
            .iter()
            .find(|column| column.id == view(id))
            .unwrap()
            .safe_flows
            .iter()
            .map(|flow| (flow.target_label.as_str(), flow.edge_count))
            .collect::<Vec<_>>()
    };
    assert!(safe_flows("public").is_empty());
    assert!(safe_flows("contractors").is_empty());
    assert_eq!(safe_flows("partners"), vec![("shared", 2)]);
    assert_eq!(
        safe_flows("maintainer"),
        vec![("shared", 2), ("partner-only", 1)]
    );
    assert_eq!(matrix.cells.len(), 16);
    assert_eq!(matrix.total_confirmed_edges, 5);
    assert_eq!(matrix.total_crossings, 3);
    assert_eq!(matrix.total_crossings, report.findings.len());
    let cell = |source: &str, target: &str| {
        matrix
            .cells
            .iter()
            .find(|cell| cell.source_label == zone(source) && cell.target_label == zone(target))
            .unwrap()
    };
    let public_to_shared = cell("public", "shared");
    assert_eq!(public_to_shared.exposed_views, vec![view("public")]);
    assert_eq!(
        public_to_shared.severity,
        Some(DependencyCrossingSeverity::Anyone)
    );
    let shared_to_partner_only = cell("shared", "partner-only");
    assert_eq!(
        shared_to_partner_only.exposed_views,
        vec![view("contractors")]
    );
    assert_eq!(
        shared_to_partner_only.severity,
        Some(DependencyCrossingSeverity::Assigned)
    );
    let shared_to_private = cell("shared", "private");
    assert_eq!(
        shared_to_private.exposed_views,
        vec![view("partners"), view("contractors")]
    );
    assert_eq!(shared_to_private.sample_edges.len(), 1);
    let shared_to_shared = cell("shared", "shared");
    assert_eq!(shared_to_shared.edge_count, 1);
    assert!(!shared_to_shared.crossing);
    let partner_only_to_shared = cell("partner-only", "shared");
    assert_eq!(partner_only_to_shared.edge_count, 1);
    assert!(partner_only_to_shared.exposed_views.is_empty());
}

#[test]
fn views_with_identical_zone_sets_report_identical_safe_flows_regardless_of_view_id() {
    let config = RepoConfig::parse_json(
        br#"{
            "kind": "scope.repo-config",
            "version": 5,
            "zones": ["public","frontend","shared","private"],
            "views": [
                {"id":"maintainer","name":"Maintainers","zones":"all","readers":"assigned"},
                {"id":"public","name":"Public","zones":["public"],"readers":"anyone"},
                {"id":"frontend","name":"Frontend","zones":["public","frontend","shared"],"readers":"assigned"},
                {"id":"frontend-agent","name":"Frontend agent","zones":["public","frontend","shared"],"readers":"assigned"}
            ],
            "files": {
                "default": "private",
                "rules": [
                    {"path":"/public/**","zone":"public"},
                    {"path":"/frontend/**","zone":"frontend"},
                    {"path":"/shared/**","zone":"shared"}
                ]
            }
        }"#,
    )
    .unwrap();
    let graph = DependencyGraph::from_analysis(&analysis(&[
        ("shared/x.ts", "frontend/a.ts", DependencyEdgeKind::Import),
        ("frontend/a.ts", "public/p.ts", DependencyEdgeKind::Import),
    ]));

    let matrix = graph.view_closure_matrix(&config, 2).unwrap();
    let safe_flows = |id: &str| {
        matrix
            .views
            .iter()
            .find(|column| column.id == view(id))
            .unwrap()
            .safe_flows
            .clone()
    };

    assert_eq!(
        safe_flows("frontend"),
        vec![ViewSafeFlow {
            target_label: zone("public"),
            edge_count: 1,
        }]
    );
    assert_eq!(safe_flows("frontend-agent"), safe_flows("frontend"));
}

#[test]
fn extractor_and_view_manifest_keys_are_canonical() {
    assert_eq!(
        ExtractorVersions::from(BTreeMap::from([
            ("rust".to_string(), "syn@2".to_string()),
            ("js-ts".to_string(), "oxc@1".to_string()),
        ]))
        .canonical_key(),
        "js-ts=oxc@1;rust=syn@2"
    );
    assert_eq!(
        ExtractorVersions::js_ts_default().get("js-ts"),
        Some(DEPENDENCY_ANALYZER_VERSION)
    );

    let public = view("public");
    let entry = |path, git_oid| ViewManifestEntry {
        path,
        git_oid,
        git_file_mode: "100644",
    };
    let hash = view_manifest_hash(&public, &[entry("b.ts", "2"), entry("a.ts", "1")]);
    assert_eq!(
        hash,
        view_manifest_hash(&public, &[entry("a.ts", "1"), entry("b.ts", "2")])
    );
    assert_eq!(hash.len(), 64);
    assert_ne!(
        hash,
        view_manifest_hash(&view("partners"), &[entry("a.ts", "1"), entry("b.ts", "2")])
    );
    assert_ne!(
        hash,
        view_manifest_hash(&public, &[entry("a.ts", "2"), entry("b.ts", "1")])
    );
    assert_ne!(
        view_manifest_hash(&public, &[entry("ab", "c")]),
        view_manifest_hash(&public, &[entry("a", "bc")])
    );
    assert_ne!(
        full_view_manifest_hash(&public, "a"),
        full_view_manifest_hash(&public, "b")
    );
}

#[test]
fn view_manifest_hash_distinguishes_a_symlink_from_a_regular_file_with_the_same_blob() {
    let public = view("public");
    let entry = |git_file_mode| ViewManifestEntry {
        path: "src/config.ts",
        git_oid: "1111111111111111111111111111111111111111",
        git_file_mode,
    };
    let regular = view_manifest_hash(&public, &[entry("100644")]);
    assert_ne!(regular, view_manifest_hash(&public, &[entry("120000")]));
    assert_ne!(regular, view_manifest_hash(&public, &[entry("100755")]));
}

#[test]
fn view_manifest_entries_list_only_paths_the_view_shows() {
    let config = RepoConfig::parse_json(
        br#"{
            "kind": "scope.repo-config",
            "version": 5,
            "zones": ["public","private"],
            "views": [
                {"id":"maintainer","name":"Maintainers","zones":"all","readers":"assigned"},
                {"id":"public","name":"Public","zones":["public"],"readers":"anyone"}
            ],
            "files": {
                "default": "private",
                "rules": [{"path":"/public/**","zone":"public"}]
            }
        }"#,
    )
    .unwrap();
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
    let commit = "1".repeat(40);
    let unsupported_only = DependencyGraph::from_parts(
        commit.as_str(),
        ExtractorVersions::js_ts_default(),
        vec![DependencyGraphNodeInput {
            kind: DependencyNodeKind::File,
            key: "README.md".into(),
            language: None,
            coverage: DependencyNodeCoverage::Unsupported,
        }],
        Vec::new(),
        Vec::new(),
    );
    assert!(unsupported_only.is_unsupported());

    let empty = DependencyGraph::from_parts(
        commit.as_str(),
        ExtractorVersions::js_ts_default(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    assert!(!empty.is_unsupported());

    let analyzed = DependencyGraph::from_parts(
        commit.as_str(),
        ExtractorVersions::js_ts_default(),
        vec![
            DependencyGraphNodeInput {
                kind: DependencyNodeKind::File,
                key: "README.md".into(),
                language: None,
                coverage: DependencyNodeCoverage::Unsupported,
            },
            DependencyGraphNodeInput {
                kind: DependencyNodeKind::File,
                key: "src/lib.rs".into(),
                language: Some("rust".into()),
                coverage: DependencyNodeCoverage::Analyzed,
            },
        ],
        Vec::new(),
        Vec::new(),
    );
    assert!(!analyzed.is_unsupported());

    let with_gap = DependencyGraph::from_parts(
        commit.as_str(),
        ExtractorVersions::js_ts_default(),
        vec![DependencyGraphNodeInput {
            kind: DependencyNodeKind::File,
            key: "README.md".into(),
            language: None,
            coverage: DependencyNodeCoverage::Unsupported,
        }],
        Vec::new(),
        vec![DependencyGap {
            path: ".".into(),
            reason: "failed".into(),
        }],
    );
    assert!(!with_gap.is_unsupported());
}
