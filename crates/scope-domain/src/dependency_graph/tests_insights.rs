use super::test_helpers::{edge, graph};
use super::*;
use crate::{
    dependency_analysis::{DependencyAnalysisError, DependencyCrossingSeverity, DependencyFinding},
    repo_config::{RepoConfig, fixtures::zoned_config},
    views::{ZoneId, fixtures::zone},
};
use DependencyEdgeKind::Import;
use DependencyEdgePrecision::{Confirmed, Heuristic};
use DependencyNodeCoverage::{Analyzed, Unsupported};

fn config() -> RepoConfig {
    zoned_config(
        &["public", "partners", "private"],
        &[("partners", &["public", "partners"])],
        "public",
        &[("/partners/**", "partners")],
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
    use FileReachabilityStatus::{NoKnownReferences, Reachable, UnknownDueToGaps};
    let graph = graph(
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
            ("src/main.ts", "src/a.ts", Import, Confirmed),
            ("src/a.ts", "src/b.ts", Import, Confirmed),
            ("src/b.ts", "src/c.ts", Import, Confirmed),
            ("src/main.ts", "src/c.ts", Import, Heuristic),
            ("src/main.test.ts", "src/orphan.ts", Import, Confirmed),
        ],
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
fn request_diff_reports_edges_crossings_and_files_that_lost_their_last_reference() {
    let files = [
        ("src/main.ts", Analyzed),
        ("src/a.ts", Analyzed),
        ("src/b.ts", Analyzed),
        ("src/c.py", Unsupported),
        ("partners/p.ts", Analyzed),
    ];
    let base = DependencyGraph {
        commit_oid: "base".into(),
        ..graph(
            &files,
            &[
                ("src/main.ts", "src/a.ts", Import, Confirmed),
                ("src/main.ts", "src/b.ts", Import, Confirmed),
                ("src/main.ts", "src/c.py", Import, Confirmed),
                ("src/main.ts", "partners/p.ts", Import, Confirmed),
            ],
        )
    };
    let head = graph(
        &files,
        &[
            ("src/main.ts", "src/a.ts", Import, Confirmed),
            ("src/a.ts", "partners/p.ts", Import, Confirmed),
        ],
    );
    let roots = [root("src/main.ts", DependencyRootKind::FrameworkRoute)];
    let diff = diff_dependency_graphs(&base, &head, &config(), &roots, &roots).unwrap();
    assert_eq!(
        (diff.base_commit_oid.as_str(), diff.head_commit_oid.as_str()),
        ("base", "head")
    );
    assert_eq!(
        diff.added_edges,
        [edge("src/a.ts", "partners/p.ts", Import, Confirmed)]
    );
    assert_eq!(
        diff.removed_edges,
        [
            edge("src/main.ts", "partners/p.ts", Import, Confirmed),
            edge("src/main.ts", "src/b.ts", Import, Confirmed),
            edge("src/main.ts", "src/c.py", Import, Confirmed),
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
fn witness_paths_stay_bounded_on_deep_import_chains() {
    let paths = (0..500)
        .map(|index| format!("src/f{index:03}.ts"))
        .collect::<Vec<_>>();
    let files = paths
        .iter()
        .map(|path| (path.as_str(), Analyzed))
        .collect::<Vec<_>>();
    let edges = paths
        .windows(2)
        .map(|pair| (pair[0].as_str(), pair[1].as_str(), Import, Confirmed))
        .collect::<Vec<_>>();
    let graph = graph(&files, &edges);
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
    let witness = |index: usize| {
        let entry = reachability.entry(&paths[index]).unwrap();
        (entry.witness_path.clone(), entry.witness_omitted_count)
    };
    let path_set = |indexes: &[usize]| indexes.iter().map(|index| paths[*index].clone()).collect();
    assert_eq!(witness(5), (path_set(&[0, 1, 2, 3, 4, 5]), 0));
    assert_eq!(witness(6).1, 1);
    assert_eq!(witness(499), (path_set(&[0, 495, 496, 497, 498, 499]), 494));
}

#[test]
fn what_if_moves_files_between_zones_and_reports_the_exact_crossing_changes() {
    let graph = graph(
        &[
            ("src/main.ts", Analyzed),
            ("src/util.ts", Analyzed),
            ("partners/p.ts", Analyzed),
        ],
        &[
            ("src/main.ts", "partners/p.ts", Import, Confirmed),
            ("src/main.ts", "src/util.ts", Import, Confirmed),
        ],
    );
    let config = config();
    let partners = zone("partners");
    let simulate = |path: &str, target_zone: &ZoneId| {
        let target_zone = target_zone.clone();
        let moves = [VisibilityMove {
            path: path.into(),
            target_zone,
        }];
        graph.simulate_visibility_what_if(&config, &moves, 5)
    };
    let result = simulate("src/util.ts", &partners).unwrap();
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

    let resolved = simulate("src/main.ts", &partners).unwrap();
    assert_eq!(resolved.after_crossing_count, 0);
    assert_eq!(resolved.resolved_crossings.len(), 1);
    assert_eq!(config.files.rules.len(), 1);

    let unknown = zone("nobody");
    assert_eq!(
        simulate("src/main.ts", &unknown),
        Err(DependencyAnalysisError::UnknownZone(unknown))
    );
    for path in ["/src/main.ts", "src/../main.ts", ".scope/RULES.md"] {
        assert_eq!(
            simulate(path, &partners),
            Err(DependencyAnalysisError::InvalidPath(path.into()))
        );
    }
}
