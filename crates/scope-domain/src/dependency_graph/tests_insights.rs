use super::*;
use crate::{
    dependency_analysis::{DependencyAnalysisError, DependencyCrossingSeverity, DependencyFinding},
    repo_config::RepoConfig,
    views::ViewId,
};

fn config(roots: &str) -> RepoConfig {
    RepoConfig::parse_json(
        format!(
            r#"{{
                "kind": "scope.repo-config",
                "version": 4,
                "views": [
                    {{"id":"maintainer","name":"Maintainers","includes":"all","readers":"assigned"}},
                    {{"id":"public","name":"Public","includes":[],"readers":"anyone"}},
                    {{"id":"partners","name":"Partners","includes":["public"],"readers":"assigned"}}
                ],
                "files": {{
                    "default": "public",
                    "rules": [{{"path":"/partners/**","view":"partners"}}]
                }},
                "dependencies": {{"roots": {roots}}}
            }}"#
        )
        .as_bytes(),
    )
    .unwrap()
}

fn file(path: &str, coverage: DependencyNodeCoverage) -> DependencyGraphNodeInput {
    DependencyGraphNodeInput {
        kind: DependencyNodeKind::File,
        key: path.into(),
        language: None,
        coverage,
    }
}

fn edge(
    source: &str,
    target: &str,
    precision: DependencyEdgePrecision,
) -> DependencyGraphEdgeInput {
    DependencyGraphEdgeInput {
        source_kind: DependencyNodeKind::File,
        source_key: source.into(),
        target_kind: DependencyNodeKind::File,
        target_key: target.into(),
        kind: DependencyEdgeKind::Import,
        precision,
    }
}

fn graph(
    commit: &str,
    files: &[(&str, DependencyNodeCoverage)],
    edges: &[(&str, &str, DependencyEdgePrecision)],
    gaps: Vec<DependencyGap>,
) -> DependencyGraph {
    DependencyGraph::from_parts(
        commit,
        ExtractorVersions::js_ts_default(),
        files
            .iter()
            .map(|(path, coverage)| file(path, *coverage))
            .collect(),
        edges
            .iter()
            .map(|(source, target, precision)| edge(source, target, *precision))
            .collect(),
        gaps,
    )
}

fn root(path: &str, kind: DependencyRootKind) -> DependencyRoot {
    DependencyRoot::new(path, kind, "test")
}

fn statuses(reachability: &RepositoryReachability) -> Vec<(&str, FileReachabilityStatus)> {
    reachability
        .entries
        .iter()
        .map(|entry| (entry.path.as_str(), entry.status))
        .collect()
}

#[test]
fn reachability_reports_shortest_witnesses_and_only_claims_no_references_without_gaps() {
    use DependencyEdgePrecision::{Confirmed, Heuristic};
    use DependencyNodeCoverage::{Analyzed, Unsupported};
    use FileReachabilityStatus::{NoKnownReferences, Reachable, UnknownDueToGaps};
    let graph = graph(
        "head",
        &[
            ("src/main.ts", Analyzed),
            ("src/a.ts", Analyzed),
            ("src/b.ts", Analyzed),
            ("src/c.ts", Analyzed),
            ("src/orphan.ts", Analyzed),
            ("src/api.generated.ts", Analyzed),
            ("src/tool.py", Unsupported),
            ("src/main.test.ts", Analyzed),
        ],
        &[
            ("src/main.ts", "src/a.ts", Confirmed),
            ("src/a.ts", "src/b.ts", Confirmed),
            ("src/b.ts", "src/c.ts", Confirmed),
            ("src/main.ts", "src/c.ts", Heuristic),
            ("src/main.test.ts", "src/orphan.ts", Confirmed),
        ],
        Vec::new(),
    );
    let roots = [
        root("src/main.ts", DependencyRootKind::FrameworkRoute),
        root("src/main.test.ts", DependencyRootKind::Test),
        root("src/missing.ts", DependencyRootKind::Configured),
    ];
    let production = graph.compute_reachability(&roots, ReachabilityProfile::Production);
    assert_eq!(production.roots, [roots[0].clone()]);
    assert_eq!(
        statuses(&production),
        [
            ("src/a.ts", Reachable),
            ("src/api.generated.ts", UnknownDueToGaps),
            ("src/b.ts", Reachable),
            ("src/c.ts", Reachable),
            ("src/main.test.ts", NoKnownReferences),
            ("src/main.ts", Reachable),
            ("src/orphan.ts", NoKnownReferences),
            ("src/tool.py", UnknownDueToGaps),
        ]
    );
    let c = production.entry("src/c.ts").unwrap();
    assert_eq!(c.witness_path, ["src/main.ts", "src/c.ts"]);
    assert_eq!(c.root, Some(roots[0].clone()));
    let generated = production.entry("src/api.generated.ts").unwrap();
    assert!(generated.excluded_generated_or_vendored);
    assert_eq!(generated.reasons, ["generated or vendored file excluded"]);
    assert_eq!(
        production.entry("src/tool.py").unwrap().reasons,
        ["file language or content not analyzed"]
    );
    assert_eq!(
        (
            production.reachable_count,
            production.no_known_references_count,
            production.unknown_count
        ),
        (4, 2, 2)
    );

    let all = graph.compute_reachability(&roots, ReachabilityProfile::All);
    assert_eq!(
        all.entry("src/orphan.ts").unwrap().witness_path,
        ["src/main.test.ts", "src/orphan.ts"]
    );
    assert_eq!(all.no_known_references_count, 0);

    let rootless = graph.compute_reachability(&[], ReachabilityProfile::All);
    assert_eq!(rootless.reachable_count, 0);
    assert_eq!(rootless.no_known_references_count, 0);
    assert_eq!(
        rootless.entry("src/a.ts").unwrap().reasons,
        ["no entry roots detected for this profile"]
    );

    let gapped = DependencyGraph {
        gaps: vec![DependencyGap {
            path: "src/a.ts".into(),
            reason: "unresolved import: ./dynamic".into(),
        }],
        ..graph
    };
    let gapped = gapped.compute_reachability(&roots, ReachabilityProfile::Production);
    assert_eq!(gapped.no_known_references_count, 0);
    assert_eq!(
        gapped.entry("src/orphan.ts").unwrap().reasons,
        ["analysis has coverage gaps: src/a.ts: unresolved import: ./dynamic"]
    );
}

#[test]
fn generated_and_vendored_paths_are_recognized_by_name_and_directory() {
    for path in [
        "web/src/api/types.generated.ts",
        "src/schema.gen.ts",
        "public/lib.min.js",
        "public/lib.min.mjs",
        "src/env.d.ts",
        "vendor/lib.ts",
        "packages/a/vendored/x.js",
        "web/dist/index.js",
        "build/out.js",
        "src/generated/client.ts",
        "app/.next/server.js",
        "node_modules/pkg/index.js",
    ] {
        assert!(is_generated_or_vendored_path(path), "{path}");
    }
    for path in [
        "src/generator.ts",
        "src/builder/index.ts",
        "src/distance.ts",
        "dist.ts",
        "src/vendor.ts",
    ] {
        assert!(!is_generated_or_vendored_path(path), "{path}");
    }
}

#[test]
fn request_diff_reports_edges_crossings_and_files_that_lost_their_last_reference() {
    use DependencyEdgePrecision::Confirmed;
    use DependencyNodeCoverage::{Analyzed, Unsupported};
    let files = [
        ("src/main.ts", Analyzed),
        ("src/a.ts", Analyzed),
        ("src/b.ts", Analyzed),
        ("src/c.py", Unsupported),
        ("partners/p.ts", Analyzed),
    ];
    let base = graph(
        "base",
        &files,
        &[
            ("src/main.ts", "src/a.ts", Confirmed),
            ("src/main.ts", "src/b.ts", Confirmed),
            ("src/main.ts", "src/c.py", Confirmed),
            ("src/main.ts", "partners/p.ts", Confirmed),
        ],
        Vec::new(),
    );
    let head = graph(
        "head",
        &files,
        &[
            ("src/main.ts", "src/a.ts", Confirmed),
            ("src/a.ts", "partners/p.ts", Confirmed),
        ],
        Vec::new(),
    );
    let roots = [root("src/main.ts", DependencyRootKind::FrameworkRoute)];
    let diff = diff_dependency_graphs(&base, &head, &config("[]"), &roots, &roots).unwrap();
    assert_eq!(
        (diff.base_commit_oid.as_str(), diff.head_commit_oid.as_str()),
        ("base", "head")
    );
    assert_eq!(
        diff.added_edges,
        [edge("src/a.ts", "partners/p.ts", Confirmed)]
    );
    assert_eq!(
        diff.removed_edges,
        [
            edge("src/main.ts", "partners/p.ts", Confirmed),
            edge("src/main.ts", "src/b.ts", Confirmed),
            edge("src/main.ts", "src/c.py", Confirmed),
        ]
    );
    assert_eq!((diff.added_edge_count, diff.removed_edge_count), (1, 3));
    let pair =
        |finding: &DependencyFinding| (finding.source_path.clone(), finding.target_path.clone());
    assert_eq!(
        diff.new_crossings.iter().map(pair).collect::<Vec<_>>(),
        [("src/a.ts".to_string(), "partners/p.ts".to_string())]
    );
    assert_eq!(
        diff.resolved_crossings.iter().map(pair).collect::<Vec<_>>(),
        [("src/main.ts".to_string(), "partners/p.ts".to_string())]
    );
    assert_eq!(diff.newly_unreferenced_files, ["src/b.ts"]);
}

#[test]
fn request_diff_keeps_crossings_unresolved_when_head_could_not_analyze_the_importer() {
    use DependencyEdgePrecision::Confirmed;
    use DependencyNodeCoverage::Analyzed;
    let files = [
        ("src/a.ts", Analyzed),
        ("src/b.ts", Analyzed),
        ("partners/p.ts", Analyzed),
    ];
    let base = graph(
        "base",
        &files,
        &[
            ("src/a.ts", "partners/p.ts", Confirmed),
            ("src/b.ts", "partners/p.ts", Confirmed),
        ],
        Vec::new(),
    );
    let head_edges = [("src/b.ts", "partners/p.ts", Confirmed)];
    let syntax_error = DependencyGap {
        path: "src/a.ts".into(),
        reason: "syntax error".into(),
    };
    let head = graph("head", &files, &head_edges, vec![syntax_error]);
    let diff = diff_dependency_graphs(&base, &head, &config("[]"), &[], &[]).unwrap();
    assert_eq!(
        diff.removed_edges,
        [edge("src/a.ts", "partners/p.ts", Confirmed)]
    );
    assert!(diff.resolved_crossings.is_empty());

    let base = graph(
        "base",
        &files,
        &[("src/b.ts", "partners/p.ts", Confirmed)],
        Vec::new(),
    );
    let repo_gap = DependencyGap {
        path: ".".into(),
        reason: "analysis limit reached".into(),
    };
    let head = graph("head", &files, &[], vec![repo_gap]);
    let diff = diff_dependency_graphs(&base, &head, &config("[]"), &[], &[]).unwrap();
    assert!(diff.resolved_crossings.is_empty());
}

#[test]
fn witness_paths_stay_bounded_on_deep_import_chains() {
    use DependencyEdgePrecision::Confirmed;
    use DependencyNodeCoverage::Analyzed;
    let paths = (0..500)
        .map(|index| format!("src/f{index:03}.ts"))
        .collect::<Vec<_>>();
    let files = paths
        .iter()
        .map(|path| (path.as_str(), Analyzed))
        .collect::<Vec<_>>();
    let edges = paths
        .windows(2)
        .map(|pair| (pair[0].as_str(), pair[1].as_str(), Confirmed))
        .collect::<Vec<_>>();
    let graph = graph("head", &files, &edges, Vec::new());
    let roots = [root("src/f000.ts", DependencyRootKind::FrameworkRoute)];
    let reachability = graph.compute_reachability(&roots, ReachabilityProfile::All);
    assert_eq!(reachability.reachable_count, 500);
    for entry in &reachability.entries {
        assert!(
            entry.witness_path.len() <= MAX_WITNESS_NODES,
            "{}",
            entry.path
        );
        assert_eq!(entry.witness_path.first().unwrap(), "src/f000.ts");
        assert_eq!(entry.witness_path.last().unwrap(), &entry.path);
    }
    assert_eq!(
        reachability.entry("src/f005.ts").unwrap().witness_path,
        [
            "src/f000.ts",
            "src/f001.ts",
            "src/f002.ts",
            "src/f003.ts",
            "src/f004.ts",
            "src/f005.ts"
        ]
    );
    assert_eq!(
        reachability
            .entry("src/f005.ts")
            .unwrap()
            .witness_omitted_count,
        0
    );
    assert_eq!(
        reachability
            .entry("src/f006.ts")
            .unwrap()
            .witness_omitted_count,
        1
    );
    assert_eq!(
        reachability
            .entry("src/f499.ts")
            .unwrap()
            .witness_omitted_count,
        494
    );
    assert_eq!(
        reachability.entry("src/f499.ts").unwrap().witness_path,
        [
            "src/f000.ts",
            "src/f495.ts",
            "src/f496.ts",
            "src/f497.ts",
            "src/f498.ts",
            "src/f499.ts"
        ]
    );
}

#[test]
fn what_if_moves_files_between_views_and_reports_the_exact_crossing_changes() {
    use DependencyEdgePrecision::Confirmed;
    use DependencyNodeCoverage::Analyzed;
    let graph = graph(
        "head",
        &[
            ("src/main.ts", Analyzed),
            ("src/util.ts", Analyzed),
            ("partners/p.ts", Analyzed),
        ],
        &[
            ("src/main.ts", "partners/p.ts", Confirmed),
            ("src/main.ts", "src/util.ts", Confirmed),
        ],
        Vec::new(),
    );
    let config = config("[]");
    let partners = ViewId::parse("partners").unwrap();
    let result = graph
        .simulate_visibility_what_if(
            &config,
            &[VisibilityMove {
                path: "src/util.ts".into(),
                target_view: partners.clone(),
            }],
            5,
        )
        .unwrap();
    assert_eq!(result.commit_oid, "head");
    assert_eq!(
        (result.before_crossing_count, result.after_crossing_count),
        (1, 2)
    );
    assert_eq!(
        (result.before_anyone_count, result.after_anyone_count),
        (1, 2)
    );
    assert!(result.resolved_crossings.is_empty());
    assert_eq!(result.introduced_crossings.len(), 1);
    let introduced = &result.introduced_crossings[0];
    assert_eq!(
        (
            introduced.target_path.as_str(),
            &introduced.target_label,
            introduced.severity
        ),
        ("src/util.ts", &partners, DependencyCrossingSeverity::Anyone)
    );
    assert_eq!(result.after_matrix.total_crossings, 2);

    let resolved = graph
        .simulate_visibility_what_if(
            &config,
            &[VisibilityMove {
                path: "src/main.ts".into(),
                target_view: partners.clone(),
            }],
            5,
        )
        .unwrap();
    assert_eq!(resolved.after_crossing_count, 0);
    assert_eq!(resolved.resolved_crossings.len(), 1);
    assert_eq!(config.files.rules.len(), 1);

    let unknown = ViewId::parse("nobody").unwrap();
    assert_eq!(
        graph.simulate_visibility_what_if(
            &config,
            &[VisibilityMove {
                path: "src/main.ts".into(),
                target_view: unknown.clone(),
            }],
            5,
        ),
        Err(DependencyAnalysisError::UnknownView(unknown))
    );
    for path in ["/src/main.ts", "src/../main.ts", ".scope/RULES.md"] {
        assert_eq!(
            graph.simulate_visibility_what_if(
                &config,
                &[VisibilityMove {
                    path: path.into(),
                    target_view: partners.clone(),
                }],
                5,
            ),
            Err(DependencyAnalysisError::InvalidPath(path.into()))
        );
    }
}

#[test]
fn path_conventions_and_configured_roots_become_dependency_roots() {
    let paths = [
        "web/src/routes/$owner.tsx",
        "web/src/routes/index.test.tsx",
        "web/src/main.tsx",
        "web/src/entry-server.ts",
        "web/src/lib/util.ts",
        "web/vite.config.ts",
        "web/tsconfig.test.json",
        "site/app/blog/page.tsx",
        "site/app/blog/helpers.ts",
        "site/pages/about.jsx",
        "pkg/__tests__/math.ts",
        "pkg/math.spec.cjs",
        "tools/run.ts",
        "src/env.d.ts",
        "cmd/server/main.go",
        "cmd/server/main_test.go",
        "py/app/__main__.py",
        "py/app/test_views.py",
        "py/app/views_test.py",
        "py/conftest.py",
        "py/app/views.py",
        "deploy/Dockerfile",
        "deploy/Dockerfile.worker",
        "deploy/api.dockerfile",
        "Containerfile",
        "Makefile",
        "build/rules.mk",
        ".github/workflows/ci.yml",
        ".github/workflows/nested/ci.yml",
    ]
    .map(String::from);
    let roots = discover_roots_from_paths(&paths, &config(r#"["/tools/**"]"#));
    let found = roots
        .iter()
        .map(|root| (root.path.as_str(), root.kind))
        .collect::<Vec<_>>();
    use DependencyRootKind::{Configured, FrameworkRoute, PackageEntry, Script, Test, Workflow};
    assert_eq!(
        found,
        [
            (".github/workflows/ci.yml", Workflow),
            ("Containerfile", PackageEntry),
            ("Makefile", Script),
            ("build/rules.mk", Script),
            ("cmd/server/main_test.go", Test),
            ("deploy/Dockerfile", PackageEntry),
            ("deploy/Dockerfile.worker", PackageEntry),
            ("deploy/api.dockerfile", PackageEntry),
            ("pkg/__tests__/math.ts", Test),
            ("pkg/math.spec.cjs", Test),
            ("py/app/__main__.py", PackageEntry),
            ("py/app/test_views.py", Test),
            ("py/app/views_test.py", Test),
            ("py/conftest.py", Test),
            ("site/app/blog/page.tsx", FrameworkRoute),
            ("site/pages/about.jsx", FrameworkRoute),
            ("tools/run.ts", Configured),
            ("web/src/entry-server.ts", FrameworkRoute),
            ("web/src/main.tsx", FrameworkRoute),
            ("web/src/routes/$owner.tsx", FrameworkRoute),
            ("web/src/routes/index.test.tsx", Test),
            ("web/tsconfig.test.json", FrameworkRoute),
            ("web/vite.config.ts", FrameworkRoute),
        ]
    );
    let source = |path: &str| {
        roots
            .iter()
            .find(|root| root.path == path)
            .map(|root| root.source.as_str())
    };
    assert_eq!(
        source("tools/run.ts"),
        Some("repo config dependencies.roots /tools/**")
    );
    assert_eq!(
        source("deploy/Dockerfile"),
        Some("container build file convention")
    );
}

#[test]
fn production_reachability_skips_test_only_edges_that_the_all_profile_follows() {
    use DependencyNodeCoverage::Analyzed;
    let edge = |source: &str, target: &str, kind| DependencyGraphEdgeInput {
        kind,
        ..self::edge(source, target, DependencyEdgePrecision::Confirmed)
    };
    let graph = DependencyGraph::from_parts(
        "a".repeat(40),
        ExtractorVersions::js_ts_default(),
        ["src/lib.rs", "src/tests.rs", "partners/helper.rs"]
            .map(|path| file(path, Analyzed))
            .to_vec(),
        vec![
            edge("src/lib.rs", "src/tests.rs", DependencyEdgeKind::TestModule),
            edge(
                "src/tests.rs",
                "partners/helper.rs",
                DependencyEdgeKind::TestModule,
            ),
        ],
        Vec::new(),
    );
    let roots = [root("src/lib.rs", DependencyRootKind::PackageEntry)];
    use FileReachabilityStatus::{NoKnownReferences, Reachable};

    assert_eq!(
        statuses(&graph.compute_reachability(&roots, ReachabilityProfile::Production)),
        [
            ("partners/helper.rs", NoKnownReferences),
            ("src/lib.rs", Reachable),
            ("src/tests.rs", NoKnownReferences),
        ]
    );
    assert_eq!(
        statuses(&graph.compute_reachability(&roots, ReachabilityProfile::All)),
        [
            ("partners/helper.rs", Reachable),
            ("src/lib.rs", Reachable),
            ("src/tests.rs", Reachable),
        ]
    );
    let crossings = graph.crossing_findings(&config("[]")).unwrap();
    assert_eq!(
        crossings
            .iter()
            .map(|finding| (finding.source_path.as_str(), finding.target_path.as_str()))
            .collect::<Vec<_>>(),
        [("src/tests.rs", "partners/helper.rs")]
    );
}

#[test]
fn crossings_follow_package_members_but_ignore_heuristic_and_package_root_edges() {
    use DependencyEdgeKind::{CrateReference, Import, PackageMember, PackageRoot};
    use DependencyEdgePrecision::{Confirmed, Heuristic};
    use DependencyNodeKind::{File, Package};
    let package = |key: &str| DependencyGraphNodeInput {
        kind: Package,
        key: key.into(),
        language: None,
        coverage: DependencyNodeCoverage::Package,
    };
    let link = |source: (DependencyNodeKind, &str),
                target: (DependencyNodeKind, &str),
                kind: DependencyEdgeKind,
                precision: DependencyEdgePrecision| DependencyGraphEdgeInput {
        source_kind: source.0,
        source_key: source.1.into(),
        target_kind: target.0,
        target_key: target.1.into(),
        kind,
        precision,
    };
    let go_package = "go:example.com/app/partners/lib";
    let crate_package = "cargo:partners";
    let graph = DependencyGraph::from_parts(
        "commit",
        ExtractorVersions::js_ts_default(),
        [
            "main.go",
            "partners/lib/a.go",
            "partners/lib/b.go",
            "Dockerfile",
            "partners/deploy.sh",
            "src/lib.rs",
            "partners/src/lib.rs",
        ]
        .into_iter()
        .map(|path| file(path, DependencyNodeCoverage::Analyzed))
        .chain([package(go_package), package(crate_package)])
        .collect(),
        vec![
            link((File, "main.go"), (Package, go_package), Import, Confirmed),
            link(
                (File, "partners/lib/a.go"),
                (Package, go_package),
                PackageMember,
                Confirmed,
            ),
            link(
                (Package, go_package),
                (File, "partners/lib/a.go"),
                PackageMember,
                Confirmed,
            ),
            link(
                (Package, go_package),
                (File, "partners/lib/b.go"),
                PackageMember,
                Confirmed,
            ),
            link(
                (File, "Dockerfile"),
                (File, "partners/deploy.sh"),
                DependencyEdgeKind::ConfigReference,
                Heuristic,
            ),
            link(
                (File, "src/lib.rs"),
                (Package, crate_package),
                CrateReference,
                Confirmed,
            ),
            link(
                (Package, crate_package),
                (File, "partners/src/lib.rs"),
                PackageRoot,
                Confirmed,
            ),
        ],
        Vec::new(),
    );
    let crossings = graph.crossing_findings(&config("[]")).unwrap();
    assert_eq!(
        crossings
            .iter()
            .map(|finding| (finding.source_path.as_str(), finding.target_path.as_str()))
            .collect::<Vec<_>>(),
        [
            ("main.go", "partners/lib/a.go"),
            ("main.go", "partners/lib/b.go")
        ]
    );
    let matrix = graph.view_closure_matrix(&config("[]"), 10).unwrap();
    assert_eq!(
        (matrix.total_confirmed_edges, matrix.total_crossings),
        (3, 2)
    );
}
