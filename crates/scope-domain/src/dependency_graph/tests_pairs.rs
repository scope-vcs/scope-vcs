use super::*;
use crate::{
    dependency_analysis::{DependencyCrossingSeverity, DependencyFinding, DependencyGap},
    repo_config::RepoConfig,
    views::ZoneId,
};
use std::collections::BTreeSet;

const PACKAGE: &str = "go:example.com/lib";

fn config() -> RepoConfig {
    RepoConfig::parse_json(
        br#"{
            "kind": "scope.repo-config",
            "version": 5,
            "zones": ["public","partners","private"],
            "views": [
                {"id":"maintainer","name":"Maintainers","zones":"all","readers":"assigned"},
                {"id":"public","name":"Public","zones":["public"],"readers":"anyone"},
                {"id":"partners","name":"Partners","zones":["public","partners"],"readers":"assigned"}
            ],
            "files": {
                "default": "public",
                "rules": [{"path":"/partners/**","zone":"partners"}]
            }
        }"#,
    )
    .unwrap()
}

fn node(kind: DependencyNodeKind, key: &str) -> DependencyGraphNodeInput {
    DependencyGraphNodeInput {
        kind,
        key: key.into(),
        language: None,
        coverage: match kind {
            DependencyNodeKind::File => DependencyNodeCoverage::Analyzed,
            DependencyNodeKind::Package => DependencyNodeCoverage::Package,
            DependencyNodeKind::External => DependencyNodeCoverage::External,
        },
    }
}

fn link(
    source: (DependencyNodeKind, &str),
    target: (DependencyNodeKind, &str),
    kind: DependencyEdgeKind,
    precision: DependencyEdgePrecision,
) -> DependencyGraphEdgeInput {
    DependencyGraphEdgeInput {
        source_kind: source.0,
        source_key: source.1.into(),
        target_kind: target.0,
        target_key: target.1.into(),
        kind,
        precision,
    }
}

fn go_package(commit: &str, public: usize, partners: usize) -> DependencyGraph {
    use DependencyEdgeKind::{Import, PackageMember};
    use DependencyEdgePrecision::Confirmed;
    use DependencyNodeKind::{File, Package};
    let members = (0..public)
        .map(|index| format!("lib/a{index:05}.go"))
        .chain((0..partners).map(|index| format!("partners/lib/b{index:05}.go")))
        .collect::<Vec<_>>();
    let mut edges = vec![
        link((File, "main.go"), (Package, PACKAGE), Import, Confirmed),
        link(
            (File, "lib/a00000.go"),
            (File, "partners/lib/b00000.go"),
            Import,
            Confirmed,
        ),
    ];
    for member in &members {
        edges.push(link(
            (File, member),
            (Package, PACKAGE),
            PackageMember,
            Confirmed,
        ));
        edges.push(link(
            (Package, PACKAGE),
            (File, member),
            PackageMember,
            Confirmed,
        ));
    }
    DependencyGraph::from_parts(
        commit,
        ExtractorVersions::polyglot_default(),
        members
            .iter()
            .map(|member| node(File, member))
            .chain([node(File, "main.go"), node(Package, PACKAGE)])
            .collect(),
        edges,
        Vec::new(),
    )
}

#[test]
fn package_membership_crossings_are_counted_exactly_without_expanding_every_file_pair() {
    let config = config();
    let head = go_package("head", 2_500, 2_500);
    let public_sources = 2_500 + 1;
    let crossings = public_sources * 2_500;

    let matrix = head.view_closure_matrix(&config, 3).unwrap();
    assert_eq!(
        (matrix.total_confirmed_edges, matrix.total_crossings),
        (5_000 * 4_999 + 5_000, crossings)
    );
    let cell = matrix.cells.iter().find(|cell| cell.crossing).unwrap();
    assert_eq!(
        (
            cell.source_label.as_str(),
            cell.target_label.as_str(),
            cell.edge_count
        ),
        ("public", "partners", crossings)
    );
    assert_eq!(
        cell.sample_edges
            .iter()
            .map(|edge| (edge.source_path.as_str(), edge.target_path.as_str()))
            .collect::<Vec<_>>(),
        [
            ("lib/a00000.go", "partners/lib/b00000.go"),
            ("lib/a00000.go", "partners/lib/b00001.go"),
            ("lib/a00000.go", "partners/lib/b00002.go"),
        ]
    );

    let report = head.dependency_report("test", &config).unwrap();
    assert_eq!(
        (
            report.crossing_count,
            report.anyone_crossing_count,
            report.affected_source_count,
            report.findings.len()
        ),
        (
            crossings,
            crossings,
            public_sources,
            MAX_DEPENDENCY_FINDINGS
        )
    );
    assert_eq!(
        report.findings.last().unwrap().target_path,
        format!("partners/lib/b{:05}.go", MAX_DEPENDENCY_FINDINGS - 1)
    );

    let base = go_package("base", 2_500, 0);
    let added = diff_dependency_graphs(&base, &head, &config, &[], &[]).unwrap();
    assert_eq!(
        (
            added.new_crossing_count,
            added.resolved_crossing_count,
            added.new_crossings.len()
        ),
        (crossings - 1, 0, MAX_DEPENDENCY_FINDINGS)
    );
    let removed = diff_dependency_graphs(&head, &base, &config, &[], &[]).unwrap();
    assert_eq!(
        (removed.new_crossing_count, removed.resolved_crossing_count),
        (0, crossings - 1)
    );

    let what_if = head
        .simulate_visibility_what_if(
            &config,
            &[VisibilityMove {
                path: "lib/a00001.go".into(),
                target_zone: ZoneId::parse("partners").unwrap(),
            }],
            3,
        )
        .unwrap();
    assert_eq!(
        (
            what_if.before_crossing_count,
            what_if.after_crossing_count,
            what_if.introduced_crossing_count,
            what_if.resolved_crossing_count,
        ),
        (crossings, crossings, 2_500, 2_500)
    );
    assert_eq!(what_if.introduced_crossings[0].target_path, "lib/a00001.go");
}

#[test]
fn aggregated_crossings_match_every_expanded_file_pair() {
    use DependencyEdgeKind::{Import, PackageMember, PackageRoot};
    use DependencyEdgePrecision::{Confirmed, Heuristic};
    use DependencyNodeKind::{External, File, Package};
    let files = [
        "app.go",
        "lib/a.go",
        "lib/b.go",
        "partners/lib/c.go",
        "partners/shared/d.go",
        "partners/tools/e.go",
    ];
    let edges = |head: bool| {
        let mut edges = vec![
            link((File, "app.go"), (Package, "lib"), Import, Confirmed),
            link((File, "app.go"), (Package, "shared"), Import, Confirmed),
            link((File, "app.go"), (File, "lib/b.go"), Import, Confirmed),
            link(
                (File, "lib/a.go"),
                (Package, "lib"),
                PackageMember,
                Confirmed,
            ),
            link((File, "lib/a.go"), (File, "lib/a.go"), Import, Confirmed),
            link(
                (Package, "lib"),
                (File, "lib/a.go"),
                PackageMember,
                Confirmed,
            ),
            link(
                (Package, "lib"),
                (File, "lib/b.go"),
                PackageMember,
                Confirmed,
            ),
            link(
                (Package, "shared"),
                (File, "lib/b.go"),
                PackageMember,
                Confirmed,
            ),
            link(
                (Package, "shared"),
                (File, "partners/shared/d.go"),
                PackageMember,
                Confirmed,
            ),
            link(
                (Package, "lib"),
                (File, "partners/tools/e.go"),
                PackageRoot,
                Confirmed,
            ),
            link(
                (File, "lib/b.go"),
                (File, "partners/tools/e.go"),
                Import,
                Heuristic,
            ),
        ];
        if head {
            edges.push(link(
                (Package, "lib"),
                (File, "partners/lib/c.go"),
                PackageMember,
                Confirmed,
            ));
            edges.push(link(
                (File, "lib/b.go"),
                (Package, "shared"),
                Import,
                Confirmed,
            ));
        } else {
            edges.push(link(
                (File, "app.go"),
                (File, "partners/shared/d.go"),
                Import,
                Confirmed,
            ));
        }
        edges
    };
    let graph = |commit: &str, head: bool| {
        DependencyGraph::from_parts(
            commit,
            ExtractorVersions::polyglot_default(),
            files
                .iter()
                .map(|path| node(File, path))
                .chain([node(Package, "lib"), node(Package, "shared")])
                .collect(),
            edges(head),
            if head {
                Vec::new()
            } else {
                vec![DependencyGap {
                    path: "app.go".into(),
                    reason: "unparsed".into(),
                }]
            },
        )
    };
    let expanded = |head: bool| {
        let mut pairs = BTreeSet::new();
        let edges = edges(head);
        let confirmed = edges
            .iter()
            .filter(|edge| edge.precision == Confirmed && edge.source_kind == File);
        for edge in confirmed {
            match edge.target_kind {
                File => {
                    pairs.insert((edge.source_key.clone(), edge.target_key.clone()));
                }
                Package | External => {
                    for member in edges.iter().filter(|member| {
                        member.source_key == edge.target_key
                            && member.source_kind == Package
                            && matches!(member.kind, PackageMember | PackageRoot)
                            && member.target_key != edge.source_key
                    }) {
                        pairs.insert((edge.source_key.clone(), member.target_key.clone()));
                    }
                }
            }
        }
        pairs
    };
    let crossing = |(source, target): &(String, String)| {
        !source.starts_with("partners/") && target.starts_with("partners/")
    };
    let crossing_pairs = |pairs: &BTreeSet<(String, String)>| {
        pairs
            .iter()
            .filter(|pair| crossing(pair))
            .cloned()
            .collect::<Vec<_>>()
    };
    let found = |findings: &[DependencyFinding]| {
        findings
            .iter()
            .map(|finding| (finding.source_path.clone(), finding.target_path.clone()))
            .collect::<Vec<_>>()
    };
    let config = config();
    let (base, head) = (graph("base", false), graph("head", true));
    let (base_pairs, head_pairs) = (expanded(false), expanded(true));

    let head_crossings = head.crossings(&config, 100).unwrap();
    assert_eq!(found(&head_crossings.findings), crossing_pairs(&head_pairs));
    assert_eq!(
        head_crossings.crossing_count,
        crossing_pairs(&head_pairs).len()
    );
    assert!(
        head_crossings
            .findings
            .iter()
            .all(|finding| finding.severity == DependencyCrossingSeverity::Anyone)
    );
    let matrix = head.view_closure_matrix(&config, 100).unwrap();
    assert_eq!(matrix.total_confirmed_edges, head_pairs.len());

    let diff = diff_dependency_graphs(&base, &head, &config, &[], &[]).unwrap();
    let new = crossing_pairs(&head_pairs.difference(&base_pairs).cloned().collect());
    let resolved = crossing_pairs(&base_pairs.difference(&head_pairs).cloned().collect());
    assert_eq!(found(&diff.new_crossings), new);
    assert_eq!(found(&diff.resolved_crossings), resolved);
    assert_eq!(
        (diff.new_crossing_count, diff.resolved_crossing_count),
        (new.len(), resolved.len())
    );
    let reverse = diff_dependency_graphs(&head, &base, &config, &[], &[]).unwrap();
    assert_eq!(
        found(&reverse.resolved_crossings),
        new.into_iter()
            .filter(|(source, _)| source != "app.go")
            .collect::<Vec<_>>()
    );
}

#[test]
fn package_crossings_are_not_resolved_when_the_head_member_loses_coverage() {
    use DependencyEdgeKind::{Import, PackageMember};
    use DependencyEdgePrecision::Confirmed;
    use DependencyNodeKind::{File, Package};
    const MEMBER: &str = "partners/lib/member.go";
    const DIRECT: &str = "partners/direct.go";
    let config = config();
    let nodes = || {
        vec![
            node(File, "main.go"),
            node(File, MEMBER),
            node(File, DIRECT),
            node(Package, PACKAGE),
        ]
    };
    let base = DependencyGraph::from_parts(
        "base",
        ExtractorVersions::polyglot_default(),
        nodes(),
        vec![
            link((File, "main.go"), (Package, PACKAGE), Import, Confirmed),
            link((File, "main.go"), (File, DIRECT), Import, Confirmed),
            link((File, MEMBER), (Package, PACKAGE), PackageMember, Confirmed),
            link((Package, PACKAGE), (File, MEMBER), PackageMember, Confirmed),
        ],
        Vec::new(),
    );
    let head = DependencyGraph::from_parts(
        "head",
        ExtractorVersions::polyglot_default(),
        nodes(),
        vec![link(
            (File, "main.go"),
            (Package, PACKAGE),
            Import,
            Confirmed,
        )],
        [MEMBER, DIRECT]
            .map(|path| DependencyGap {
                path: path.into(),
                reason: "file exceeds the analyzer size limit".into(),
            })
            .into(),
    );

    let diff = diff_dependency_graphs(&base, &head, &config, &[], &[]).unwrap();

    assert_eq!(diff.resolved_crossing_count, 1);
    assert_eq!(
        diff.resolved_crossings
            .iter()
            .map(|finding| (finding.source_path.as_str(), finding.target_path.as_str()))
            .collect::<Vec<_>>(),
        [("main.go", DIRECT)]
    );
    assert_eq!(diff.new_crossing_count, 0);
}

#[test]
fn a_confirmed_crate_reference_to_a_hidden_library_root_is_a_crossing() {
    use DependencyEdgeKind::{CrateReference, PackageRoot};
    use DependencyEdgePrecision::Confirmed;
    use DependencyNodeKind::{File, Package};
    const CRATE: &str = "rust:secret";
    const LIBRARY: &str = "partners/secret/src/lib.rs";
    let config = config();
    let graph = |commit: &str, linked: bool| {
        let mut edges = vec![link(
            (Package, CRATE),
            (File, LIBRARY),
            PackageRoot,
            Confirmed,
        )];
        if linked {
            edges.push(link(
                (File, "src/main.rs"),
                (Package, CRATE),
                CrateReference,
                Confirmed,
            ));
        }
        DependencyGraph::from_parts(
            commit,
            ExtractorVersions::polyglot_default(),
            vec![
                node(File, "src/main.rs"),
                node(File, LIBRARY),
                node(Package, CRATE),
            ],
            edges,
            Vec::new(),
        )
    };
    let (base, head) = (graph("base", false), graph("head", true));
    let pair = |findings: &[DependencyFinding]| {
        findings
            .iter()
            .map(|finding| (finding.source_path.clone(), finding.target_path.clone()))
            .collect::<Vec<_>>()
    };
    let expected = vec![("src/main.rs".to_string(), LIBRARY.to_string())];

    let crossings = head.crossings(&config, 10).unwrap();
    assert_eq!(pair(&crossings.findings), expected);
    assert_eq!(crossings.crossing_count, 1);
    let matrix = head.view_closure_matrix(&config, 10).unwrap();
    assert_eq!(matrix.total_crossings, 1);
    let diff = diff_dependency_graphs(&base, &head, &config, &[], &[]).unwrap();
    assert_eq!(pair(&diff.new_crossings), expected);
    let what_if = head
        .simulate_visibility_what_if(
            &config,
            &[VisibilityMove {
                path: LIBRARY.into(),
                target_zone: ZoneId::parse("public").unwrap(),
            }],
            10,
        )
        .unwrap();
    assert_eq!(
        (
            what_if.before_crossing_count,
            what_if.after_crossing_count,
            what_if.resolved_crossing_count,
        ),
        (1, 0, 1)
    );
}
