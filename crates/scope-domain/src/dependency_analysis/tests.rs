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
fn custom_views_report_sibling_crossings_after_anyone_crossings() {
    let config = RepoConfig::parse_json(
        br#"{
            "kind": "scope.repo-config",
            "version": 5,
            "zones": ["public","partners","contractors","private"],
            "views": [
                {"id":"maintainer","name":"Maintainers","zones":"all","readers":"assigned"},
                {"id":"public","name":"Public","zones":["public"],"readers":"anyone"},
                {"id":"partners","name":"Partners","zones":["public","partners"],"readers":"assigned"},
                {"id":"contractors","name":"Contractors","zones":["public","contractors"],"readers":"assigned"},
                {"id":"auditors","name":"Auditors","zones":[],"readers":"assigned"}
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
    let analysis = analysis(vec![
        edge(
            "partners/b.ts",
            "contractors/c.ts",
            DependencyEdgeKind::Import,
        ),
        edge(
            "contractors/c.ts",
            "public/a.ts",
            DependencyEdgeKind::Import,
        ),
        edge(".scope/RULES.md", "public/a.ts", DependencyEdgeKind::Import),
        edge("public/a.ts", "partners/b.ts", DependencyEdgeKind::Import),
    ]);

    let report = evaluate_dependency_analysis(&analysis, &config).unwrap();

    assert_eq!(
        report.findings,
        vec![
            DependencyFinding {
                source_path: "public/a.ts".into(),
                target_path: "partners/b.ts".into(),
                source_label: zone("public"),
                target_label: zone("partners"),
                exposed_views: vec![view("public"), view("contractors")],
                severity: DependencyCrossingSeverity::Anyone,
            },
            DependencyFinding {
                source_path: ".scope/RULES.md".into(),
                target_path: "public/a.ts".into(),
                source_label: zone("public"),
                target_label: zone("public"),
                exposed_views: vec![view("auditors")],
                severity: DependencyCrossingSeverity::Assigned,
            },
            DependencyFinding {
                source_path: "partners/b.ts".into(),
                target_path: "contractors/c.ts".into(),
                source_label: zone("partners"),
                target_label: zone("contractors"),
                exposed_views: vec![view("partners")],
                severity: DependencyCrossingSeverity::Assigned,
            },
        ]
    );
    assert_eq!(report.affected_source_count, 3);
    assert_eq!(report.anyone_crossing_count, 1);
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
fn retains_edge_kinds_but_deduplicates_report_pairs_and_source_count() {
    let analysis = analysis(vec![
        edge("public/a.ts", "private/c.ts", DependencyEdgeKind::Import),
        edge(
            "public/a.ts",
            "private/c.ts",
            DependencyEdgeKind::TypeImport,
        ),
        edge("public/a.ts", "private/d.ts", DependencyEdgeKind::ReExport),
    ]);
    assert_eq!(analysis.edges.len(), 3);

    let report = evaluate_dependency_analysis(&analysis, &config()).unwrap();
    assert_eq!(report.findings.len(), 2);
    assert_eq!(report.affected_source_count, 1);
    assert_eq!(report.anyone_crossing_count, 2);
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
fn edge_kinds_round_trip_the_analyzer_vocabulary() {
    for (kind, wire) in [
        (DependencyEdgeKind::Import, "import"),
        (DependencyEdgeKind::TypeImport, "type-import"),
        (DependencyEdgeKind::ReExport, "re-export"),
        (DependencyEdgeKind::TypeReExport, "type-re-export"),
        (DependencyEdgeKind::DynamicImport, "dynamic-import"),
        (DependencyEdgeKind::PackageRoot, "package-root"),
        (DependencyEdgeKind::Dependency, "dependency"),
        (DependencyEdgeKind::DevDependency, "dev-dependency"),
        (DependencyEdgeKind::BuildDependency, "build-dependency"),
        (DependencyEdgeKind::Module, "module"),
        (DependencyEdgeKind::Include, "include"),
        (DependencyEdgeKind::CrateReference, "crate-reference"),
        (DependencyEdgeKind::ExternCrate, "extern-crate"),
        (DependencyEdgeKind::TestModule, "test-module"),
        (DependencyEdgeKind::TestInclude, "test-include"),
        (
            DependencyEdgeKind::TestCrateReference,
            "test-crate-reference",
        ),
        (DependencyEdgeKind::TestExternCrate, "test-extern-crate"),
        (DependencyEdgeKind::Require, "require"),
        (DependencyEdgeKind::SideEffectImport, "side-effect-import"),
        (DependencyEdgeKind::PackageMember, "package-member"),
        (DependencyEdgeKind::ConfigReference, "config-reference"),
    ] {
        assert_eq!(kind.as_str(), wire);
        let json = serde_json::to_string(&kind).unwrap();
        assert_eq!(json, format!("\"{wire}\""));
        assert_eq!(
            serde_json::from_str::<DependencyEdgeKind>(&json).unwrap(),
            kind
        );
    }
    assert!(serde_json::from_str::<DependencyEdgeKind>("\"weak-import\"").is_err());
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
fn polyglot_sources_manifests_and_path_reference_configs_are_analyzer_inputs() {
    for (path, language) in [
        ("src/main.rs", Some("rust")),
        ("src/LIB.RS", Some("rust")),
        ("Cargo.toml", Some("toml")),
        ("crates/core/cargo.TOML", Some("toml")),
        ("web/index.tsx", Some("typescript")),
        ("rustfmt.toml", Some("toml")),
        ("src/main.py", Some("python")),
        ("src/types.pyi", Some("python")),
        ("pyproject.toml", Some("toml")),
        ("lib/setup.cfg", Some("ini")),
        ("cmd/main.go", Some("go")),
        ("go.mod", Some("go-mod")),
        ("go.work", Some("go-work")),
        ("Dockerfile", Some("dockerfile")),
        ("deploy/Dockerfile.prod", Some("dockerfile")),
        ("Containerfile", Some("dockerfile")),
        ("images/api.dockerfile", Some("dockerfile")),
        ("Makefile", Some("make")),
        ("build/rules.mk", Some("make")),
        ("scripts/deploy.sh", Some("shell")),
        ("scripts/setup.bash", Some("shell")),
        ("scripts/env.zsh", Some("shell")),
        ("web/site.css", Some("css")),
        ("web/theme.scss", Some("scss")),
        ("web/index.html", Some("html")),
        ("web/legacy.htm", Some("html")),
        (".github/workflows/ci.yml", Some("yaml")),
        ("compose.yaml", Some("yaml")),
        ("package.json", Some("json")),
        ("Cargo.lock", None),
        ("pnpm-lock.yaml", None),
        ("web/package-lock.json", None),
        ("npm-shrinkwrap.json", None),
        ("go.sum", None),
        ("README.md", None),
        ("assets/logo.png", None),
    ] {
        assert_eq!(analyzer_language(path), language, "{path}");
        assert_eq!(is_analyzer_input(path), language.is_some(), "{path}");
    }
}

#[test]
fn include_candidates_are_materialized_within_the_source_limit() {
    for (path, size_bytes, materialized) in [
        ("src/implementation.inc", 64, true),
        ("src/generated.rs.in", 64, true),
        ("src/TABLE.INC", MAX_INCLUDE_CANDIDATE_BYTES, true),
        ("vendor/huge.inc", MAX_INCLUDE_CANDIDATE_BYTES + 1, false),
        ("src/main.rs", MAX_INCLUDE_CANDIDATE_BYTES + 1, true),
        ("pkg/value_amd64.s", 64, true),
        ("pkg/value_amd64.s", MAX_INCLUDE_CANDIDATE_BYTES, true),
        ("pkg/huge_amd64.s", MAX_INCLUDE_CANDIDATE_BYTES + 1, false),
        ("pkg/constants/value.h", 64, true),
        ("pkg/constants/value.h", MAX_INCLUDE_CANDIDATE_BYTES, true),
        (
            "pkg/constants/huge.h",
            MAX_INCLUDE_CANDIDATE_BYTES + 1,
            false,
        ),
        (".github/workflows/ci.yml", 64, true),
        ("services/go.work", 64, true),
        ("src/message.txt", 64, false),
        ("assets/logo.png", 64, false),
    ] {
        assert_eq!(
            is_snapshot_materialized_input(path, size_bytes),
            materialized,
            "{path}"
        );
    }
    assert!(!is_analyzer_input("src/implementation.inc"));
    assert!(!is_analyzer_input("pkg/value_amd64.s"));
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

#[test]
fn polyglot_extractor_versions_accept_any_registered_combination() {
    let versions = |entries: &[(&str, &str)]| {
        ExtractorVersions::from(
            entries
                .iter()
                .map(|(name, version)| ((*name).to_owned(), (*version).to_owned()))
                .collect::<BTreeMap<_, _>>(),
        )
    };
    for accepted in [
        ExtractorVersions::polyglot_default(),
        versions(&[(RUST_EXTRACTOR, RUST_EXTRACTOR_VERSION)]),
        versions(&[
            (JS_TS_EXTRACTOR, DEPENDENCY_ANALYZER_VERSION),
            (PYTHON_EXTRACTOR, PYTHON_EXTRACTOR_VERSION),
        ]),
        versions(&[
            (GO_EXTRACTOR, GO_EXTRACTOR_VERSION),
            (PATH_REF_EXTRACTOR, PATH_REF_EXTRACTOR_VERSION),
        ]),
    ] {
        assert!(accepted.includes_polyglot_extractor(), "{accepted:?}");
    }
    for rejected in [
        ExtractorVersions::default(),
        ExtractorVersions::js_ts_default(),
        versions(&[(RUST_EXTRACTOR, RUST_EXTRACTOR_VERSION), ("cobol", "1")]),
    ] {
        assert!(!rejected.includes_polyglot_extractor(), "{rejected:?}");
    }
}
