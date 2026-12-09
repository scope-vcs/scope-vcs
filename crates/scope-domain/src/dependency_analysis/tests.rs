use super::*;
use crate::{dependency_graph::DependencyRootKind, repo_config::RepoConfigFileRule};

fn config() -> RepoConfig {
    let mut config = RepoConfig::with_default_zone(ZoneId::public());
    config.files.rules.push(RepoConfigFileRule {
        path: "/private/**".into(),
        zone: ZoneId::private(),
    });
    config
}

fn analysis(edges: Vec<DependencyEdge>) -> StoredDependencyAnalysis {
    StoredDependencyAnalysis::from_output(
        "a".repeat(40),
        AnalyzerOutput {
            analyzer_version: DEPENDENCY_ANALYZER_VERSION.into(),
            analyzed_files: vec![
                "public/a.ts".into(),
                "public/b.ts".into(),
                "private/c.ts".into(),
                "private/d.ts".into(),
            ],
            unsupported_files: vec!["src/main.rs".into()],
            edges,
            gaps: vec![DependencyGap {
                path: ".".into(),
                reason: "snapshot inventory incomplete".into(),
            }],
            discovered_roots: Vec::new(),
        },
    )
    .unwrap()
}

fn edge(source: &str, target: &str, kind: DependencyEdgeKind) -> DependencyEdge {
    DependencyEdge {
        source_path: source.into(),
        target_path: target.into(),
        kind,
    }
}

fn view(id: &str) -> ViewId {
    ViewId::parse(id).unwrap()
}

fn zone(id: &str) -> ZoneId {
    ZoneId::parse(id).unwrap()
}

#[test]
fn reports_only_direct_edges_that_expose_a_target_to_anyone() {
    let report = evaluate_dependency_analysis(
        &analysis(vec![
            edge("public/a.ts", "public/b.ts", DependencyEdgeKind::Import),
            edge("public/b.ts", "private/c.ts", DependencyEdgeKind::Import),
            edge("private/c.ts", "private/d.ts", DependencyEdgeKind::Import),
            edge("private/d.ts", "public/a.ts", DependencyEdgeKind::Import),
        ]),
        &config(),
    )
    .unwrap();

    assert_eq!(
        report.findings,
        vec![DependencyFinding {
            source_path: "public/b.ts".into(),
            target_path: "private/c.ts".into(),
            source_label: ZoneId::public(),
            target_label: ZoneId::private(),
            exposed_views: vec![ViewId::public()],
            severity: DependencyCrossingSeverity::Anyone,
        }]
    );
    assert_eq!(report.affected_source_count, 1);
    assert_eq!(report.anyone_crossing_count, 1);
    assert_eq!(report.gaps[0].path, ".");
}

#[test]
fn views_sharing_a_zone_only_report_crossings_into_zones_some_reader_lacks() {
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
    let analysis = analysis(vec![
        edge("shared/x.ts", "shared/w.ts", DependencyEdgeKind::Import),
        edge("partner/y.ts", "shared/x.ts", DependencyEdgeKind::Import),
        edge("shared/x.ts", "partner/y.ts", DependencyEdgeKind::Import),
        edge("shared/x.ts", "private/z.ts", DependencyEdgeKind::Import),
        edge("public/a.ts", "shared/x.ts", DependencyEdgeKind::Import),
    ]);

    let report = evaluate_dependency_analysis(&analysis, &config).unwrap();

    assert_eq!(
        report.findings,
        vec![
            DependencyFinding {
                source_path: "public/a.ts".into(),
                target_path: "shared/x.ts".into(),
                source_label: zone("public"),
                target_label: zone("shared"),
                exposed_views: vec![view("public")],
                severity: DependencyCrossingSeverity::Anyone,
            },
            DependencyFinding {
                source_path: "shared/x.ts".into(),
                target_path: "partner/y.ts".into(),
                source_label: zone("shared"),
                target_label: zone("partner-only"),
                exposed_views: vec![view("contractors")],
                severity: DependencyCrossingSeverity::Assigned,
            },
            DependencyFinding {
                source_path: "shared/x.ts".into(),
                target_path: "private/z.ts".into(),
                source_label: zone("shared"),
                target_label: zone("private"),
                exposed_views: vec![view("partners"), view("contractors")],
                severity: DependencyCrossingSeverity::Assigned,
            },
        ]
    );
    assert_eq!(report.affected_source_count, 2);
    assert_eq!(report.anyone_crossing_count, 1);
}

#[test]
fn unsupported_means_nothing_was_analyzed_and_nothing_was_reported() {
    let output = |analyzed: Vec<String>, gaps: Vec<DependencyGap>| AnalyzerOutput {
        analyzer_version: DEPENDENCY_ANALYZER_VERSION.into(),
        analyzed_files: analyzed,
        unsupported_files: vec!["src/main.rs".into()],
        edges: Vec::new(),
        gaps,
        discovered_roots: Vec::new(),
    };
    let report = |output| {
        let analysis = StoredDependencyAnalysis::from_output("a".repeat(40), output).unwrap();
        evaluate_dependency_analysis(&analysis, &config()).unwrap()
    };

    assert!(report(output(Vec::new(), Vec::new())).is_unsupported());
    assert!(!report(output(vec!["public/a.ts".into()], Vec::new())).is_unsupported());
    let gap = DependencyGap {
        path: ".".into(),
        reason: "project configuration unreadable".into(),
    };
    assert!(!report(output(Vec::new(), vec![gap])).is_unsupported());
}

#[test]
fn rejects_non_normalized_or_absolute_analyzer_paths() {
    let base = AnalyzerOutput {
        analyzer_version: "reader".into(),
        analyzed_files: Vec::new(),
        unsupported_files: Vec::new(),
        edges: Vec::new(),
        gaps: Vec::new(),
        discovered_roots: Vec::new(),
    };
    for path in ["/src/a.ts", "src//a.ts", "src/../a.ts", "src\\a.ts", ""] {
        let root = DependencyRoot::new(path, DependencyRootKind::PackageEntry, "package.json");
        for output in [
            AnalyzerOutput {
                analyzed_files: vec![path.into()],
                ..base.clone()
            },
            AnalyzerOutput {
                discovered_roots: vec![root],
                ..base.clone()
            },
        ] {
            let error = StoredDependencyAnalysis::from_output("head", output).unwrap_err();
            assert_eq!(error, DependencyAnalysisError::InvalidPath(path.into()));
        }
    }
}

#[test]
fn a_polyglot_graph_report_includes_every_language_and_its_coverage() {
    use crate::dependency_graph::{
        DependencyEdgePrecision, DependencyGraph, DependencyGraphEdgeInput,
        DependencyGraphNodeInput, DependencyNodeCoverage, DependencyNodeKind,
    };
    let file = |path: &str, coverage| DependencyGraphNodeInput {
        kind: DependencyNodeKind::File,
        key: path.into(),
        language: None,
        coverage,
    };
    let module = |source: &str, target: &str, precision| DependencyGraphEdgeInput {
        source_kind: DependencyNodeKind::File,
        source_key: source.into(),
        target_kind: DependencyNodeKind::File,
        target_key: target.into(),
        kind: DependencyEdgeKind::Module,
        precision,
    };
    let gap = DependencyGap {
        path: "public/lib.rs".into(),
        reason: "Module missing has no source file.".into(),
    };
    let graph = DependencyGraph::from_parts(
        "a".repeat(40),
        ExtractorVersions::js_ts_default(),
        vec![
            file("public/lib.rs", DependencyNodeCoverage::Analyzed),
            file("private/secret.rs", DependencyNodeCoverage::Analyzed),
            file("private/guess.rs", DependencyNodeCoverage::Analyzed),
            file("public/notes.py", DependencyNodeCoverage::Unsupported),
        ],
        vec![
            module(
                "public/lib.rs",
                "private/secret.rs",
                DependencyEdgePrecision::Confirmed,
            ),
            module(
                "public/lib.rs",
                "private/guess.rs",
                DependencyEdgePrecision::Heuristic,
            ),
        ],
        vec![gap.clone()],
    );

    let report = graph
        .dependency_report(DEPENDENCY_ANALYZER_VERSION, &config())
        .unwrap();

    assert_eq!(
        report.findings,
        [DependencyFinding {
            source_path: "public/lib.rs".into(),
            target_path: "private/secret.rs".into(),
            source_label: ZoneId::public(),
            target_label: ZoneId::private(),
            exposed_views: vec![ViewId::public()],
            severity: DependencyCrossingSeverity::Anyone,
        }]
    );
    assert_eq!(report.analyzer_version, DEPENDENCY_ANALYZER_VERSION);
    assert_eq!(report.analyzed_file_count, 3);
    assert_eq!(report.unsupported_files, ["public/notes.py"]);
    assert_eq!(report.gaps, [gap]);
    assert_eq!(report.affected_source_count, 1);
    assert_eq!(report.anyone_crossing_count, 1);
}
