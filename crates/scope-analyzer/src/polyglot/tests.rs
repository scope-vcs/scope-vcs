use crate::{
    analyze,
    model::{EdgeKind, EdgePrecision, Language, MAX_EDGES, NodeKind, PolyglotOutput},
};
use scope_dependency_analyzer::{SnapshotManifest, SnapshotManifestEntry, write_snapshot_manifest};
use scope_domain::{
    dependency_analysis::{
        MAX_INCLUDE_CANDIDATE_BYTES, is_analyzer_input, is_snapshot_materialized_input,
    },
    dependency_graph::{DependencyRoot, DependencyRootKind},
};
use scope_polyglot_adapters::{
    EDGE_BUDGET_EXHAUSTED, is_go_input, is_python_input, scans_path_references,
};
use std::fs;

fn write(root: &std::path::Path, files: &[(&str, &[u8])]) {
    for (path, contents) in files {
        let absolute = root.join(path);
        fs::create_dir_all(absolute.parent().expect("fixture parent")).expect("fixture directory");
        fs::write(absolute, contents).expect("fixture file");
    }
}

fn node_kind(output: &PolyglotOutput, id: &str) -> Option<NodeKind> {
    output
        .nodes
        .iter()
        .find(|node| node.id == id)
        .map(|node| node.kind)
}

#[test]
fn every_path_an_adapter_reads_is_materialized_as_an_analyzer_input() {
    for path in [
        "app/main.py",
        "app/types.pyi",
        "pyproject.toml",
        "lib/setup.cfg",
        "cmd/server/main.go",
        "go.mod",
        "go.work",
        "Dockerfile",
        "deploy/Dockerfile.prod",
        "Containerfile",
        "images/api.dockerfile",
        "Makefile",
        "makefile",
        "GNUmakefile",
        "build/rules.mk",
        "scripts/deploy.sh",
        "scripts/setup.bash",
        "scripts/env.zsh",
        "web/site.css",
        "web/theme.scss",
        "web/index.html",
        "web/legacy.htm",
        "rustfmt.toml",
        ".github/workflows/ci.yml",
        "compose.yaml",
        "package.json",
        "pnpm-lock.yaml",
        "package-lock.json",
        "npm-shrinkwrap.json",
        "Cargo.lock",
        "README.md",
    ] {
        let read = is_python_input(path) || is_go_input(path) || scans_path_references(path);
        assert_eq!(read, is_analyzer_input(path), "{path}");
    }
    assert!(is_go_input("pkg/value_amd64.s"));
    assert!(is_snapshot_materialized_input("pkg/value_amd64.s", 64));
    assert!(is_go_input("pkg/constants/value.h"));
    assert!(is_snapshot_materialized_input("pkg/constants/value.h", 64));
    for manifest in ["vendor/modules.txt", "app/vendor/modules.txt"] {
        assert!(is_go_input(manifest), "{manifest}");
        assert!(is_snapshot_materialized_input(manifest, 64), "{manifest}");
        assert!(
            !is_snapshot_materialized_input(manifest, MAX_INCLUDE_CANDIDATE_BYTES + 1),
            "{manifest}"
        );
    }
    assert!(!is_go_input("app/myvendor/modules.txt"));
}

#[test]
fn adapter_results_become_namespaced_graph_nodes_with_preserved_precision() {
    let root = tempfile::tempdir().expect("snapshot");
    write(
        root.path(),
        &[
            ("pyproject.toml", b"[project]\nname = \"app\"\n"),
            ("src/app/__init__.py", b""),
            (
                "src/app/main.py",
                b"import requests\nfrom app import util\n",
            ),
            ("src/app/util.py", b""),
            ("go.mod", b"module example.com/svc\n"),
            ("main.go", b"package main\n\nimport \"fmt\"\n"),
            ("Dockerfile", b"COPY ./scripts/run.sh /run.sh\n"),
            ("scripts/run.sh", b"echo run\n"),
            ("broken.sh", &[0xff, 0xfe]),
        ],
    );

    let output = analyze(
        root.path(),
        None,
        &[Language::Python, Language::Go, Language::PathRefs],
    );

    assert_eq!(
        node_kind(&output, "py-external:requests"),
        Some(NodeKind::External)
    );
    assert_eq!(
        node_kind(&output, "go-external:fmt"),
        Some(NodeKind::External)
    );
    assert_eq!(node_kind(&output, "go:."), Some(NodeKind::Package));
    let precision = |source: &str, target: &str, kind: EdgeKind| {
        output
            .edges
            .iter()
            .find(|edge| edge.source == source && edge.target == target && edge.kind == kind)
            .map(|edge| edge.precision)
    };
    assert_eq!(
        precision("src/app/main.py", "src/app/util.py", EdgeKind::Import),
        Some(EdgePrecision::Confirmed)
    );
    assert_eq!(
        precision("main.go", "go:.", EdgeKind::PackageMember),
        Some(EdgePrecision::Confirmed)
    );
    assert_eq!(
        precision("Dockerfile", "scripts/run.sh", EdgeKind::ConfigReference),
        Some(EdgePrecision::Heuristic)
    );
    assert!(
        output
            .gaps
            .iter()
            .any(|gap| gap.path == "broken.sh" && gap.reason == "file is not valid UTF-8")
    );
    assert!(!output.analyzed_files.contains(&"broken.sh".to_owned()));
    assert!(output.roots.contains(&DependencyRoot::new(
        "main.go",
        DependencyRootKind::PackageEntry,
        "go package main",
    )));
}

#[test]
fn unmaterialized_adapter_inputs_are_reported_instead_of_read() {
    let root = tempfile::tempdir().expect("snapshot");
    let repository = root.path().join("repository");
    write(
        &repository,
        &[
            ("app.py", b"import lazy\n"),
            ("lazy.py", b"this file must not be read"),
        ],
    );
    let entry = |path: &str, materialized: bool| SnapshotManifestEntry {
        path: path.to_owned(),
        size_bytes: fs::metadata(repository.join(path))
            .expect("fixture metadata")
            .len(),
        materialized,
    };
    let manifest_path = root.path().join("manifest.json");
    write_snapshot_manifest(
        &manifest_path,
        &SnapshotManifest {
            files: vec![entry("app.py", true), entry("lazy.py", false)],
        },
    )
    .expect("manifest");

    let output = analyze(&repository, Some(&manifest_path), &[Language::Python]);

    assert_eq!(output.analyzed_files, ["app.py"]);
    assert!(output.edges.iter().any(|edge| edge.source == "app.py"
        && edge.target == "lazy.py"
        && edge.kind == EdgeKind::Import));
    assert!(output.gaps.iter().any(
        |gap| gap.path == "lazy.py" && gap.reason == "file is not materialized in the snapshot"
    ));
}

#[test]
fn exhausted_adapter_edge_budgets_become_one_repository_wide_gap() {
    let root = tempfile::tempdir().expect("snapshot");
    let source = b"package assets\n\nimport \"embed\"\n\n//go:embed static/*\nvar files embed.FS\n";
    let mut files = vec![
        ("go.mod".to_owned(), b"module example.com/app\n".to_vec()),
        (
            "Dockerfile".to_owned(),
            b"COPY ./assets/static/asset0.txt /\n".to_vec(),
        ),
    ];
    files.extend((0..500).map(|index| (format!("assets/source{index}.go"), source.to_vec())));
    files.extend((0..500).map(|index| (format!("assets/static/asset{index}.txt"), Vec::new())));
    let borrowed = files
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_slice()))
        .collect::<Vec<_>>();
    write(root.path(), &borrowed);

    let output = analyze(root.path(), None, &[Language::Go, Language::PathRefs]);

    assert_eq!(output.edges.len(), MAX_EDGES);
    assert!(!output.edges.iter().any(|edge| edge.source == "Dockerfile"));
    let repository_gaps = output
        .gaps
        .iter()
        .filter(|gap| gap.path.is_empty())
        .map(|gap| gap.reason.as_str())
        .collect::<Vec<_>>();
    assert_eq!(repository_gaps, [EDGE_BUDGET_EXHAUSTED]);
    let graph = output.to_dependency_graph("0000000000000000000000000000000000000000");
    assert!(
        graph
            .gaps
            .iter()
            .any(|gap| gap.path == "." && gap.reason == EDGE_BUDGET_EXHAUSTED)
    );
}

fn analyze_go_snapshot(files: &[(&str, &[u8])]) -> PolyglotOutput {
    let root = tempfile::tempdir().expect("snapshot");
    let repository = root.path().join("repository");
    write(&repository, files);
    let manifest_path = root.path().join("manifest.json");
    write_snapshot_manifest(
        &manifest_path,
        &SnapshotManifest {
            files: files
                .iter()
                .map(|(path, contents)| SnapshotManifestEntry {
                    path: (*path).to_owned(),
                    size_bytes: contents.len() as u64,
                    materialized: is_snapshot_materialized_input(path, contents.len() as u64),
                })
                .collect(),
        },
    )
    .expect("manifest");
    analyze(&repository, Some(&manifest_path), &[Language::Go])
}

fn confirmed_include(output: &PolyglotOutput, source: &str, target: &str) -> bool {
    output.edges.iter().any(|edge| {
        edge.source == source
            && edge.target == target
            && edge.kind == EdgeKind::Include
            && edge.precision == EdgePrecision::Confirmed
    })
}

#[test]
fn go_assembly_includes_in_a_production_snapshot_become_confirmed_edges() {
    let output = analyze_go_snapshot(&[
        ("go.mod", b"module example.com/app\n"),
        (
            "main.go",
            b"package main\n\nfunc value() int\n\nfunc main() { println(value()) }\n",
        ),
        (
            "value_amd64.s",
            b"#include \"textflag.h\"\n#include \"constants/value.h\"\n\nTEXT \xc2\xb7value(SB),NOSPLIT,$0-8\n\tMOVQ $VALUE, ret+0(FP)\n\tRET\n",
        ),
        ("constants/value.h", b"#define VALUE 42\n"),
    ]);

    assert!(confirmed_include(
        &output,
        "value_amd64.s",
        "constants/value.h"
    ));
    assert!(output.gaps.is_empty(), "{:?}", output.gaps);
}

#[test]
fn go_assembly_headers_in_a_production_snapshot_are_followed_transitively() {
    let output = analyze_go_snapshot(&[
        ("go.mod", b"module example.com/app\n"),
        (
            "main.go",
            b"package main\n\nfunc value() int\n\nfunc main() { println(value()) }\n",
        ),
        (
            "value_amd64.s",
            b"#include \"textflag.h\"\n#include \"constants/outer.h\"\n\nTEXT \xc2\xb7value(SB),NOSPLIT,$0-8\n\tMOVQ $VALUE, ret+0(FP)\n\tRET\n",
        ),
        ("constants/outer.h", b"#include \"constants/inner.h\"\n"),
        ("constants/inner.h", b"#define VALUE 42\n"),
    ]);

    assert!(confirmed_include(
        &output,
        "value_amd64.s",
        "constants/outer.h"
    ));
    assert!(confirmed_include(
        &output,
        "constants/outer.h",
        "constants/inner.h"
    ));
    assert!(output.gaps.is_empty(), "{:?}", output.gaps);
}

#[test]
fn go_assembly_transitive_includes_resolve_from_the_assembly_directory() {
    let output = analyze_go_snapshot(&[
        ("go.mod", b"module example.com/app\n"),
        (
            "main.go",
            b"package main\n\nfunc value() int\n\nfunc main() { println(value()) }\n",
        ),
        (
            "value_amd64.s",
            b"#include \"textflag.h\"\n#include \"constants/outer.h\"\n\nTEXT \xc2\xb7value(SB),NOSPLIT,$0-8\n\tMOVQ $VALUE, ret+0(FP)\n\tRET\n",
        ),
        ("constants/outer.h", b"#include \"values.h\"\n"),
        ("values.h", b"#define VALUE 42\n"),
        ("constants/values.h", b"#define VALUE 7\n"),
    ]);

    assert!(confirmed_include(&output, "constants/outer.h", "values.h"));
    assert!(
        !output
            .edges
            .iter()
            .any(|edge| { edge.kind == EdgeKind::Include && edge.target == "constants/values.h" })
    );
    assert!(output.gaps.is_empty(), "{:?}", output.gaps);
}

#[test]
fn unmaterialized_go_headers_leave_a_gap_only_when_assembly_includes_them() {
    let huge = vec![b'\n'; MAX_INCLUDE_CANDIDATE_BYTES as usize + 1];
    let output = analyze_go_snapshot(&[
        ("go.mod", b"module example.com/app\n"),
        ("main.go", b"package main\n\nfunc main() {}\n"),
        ("value_amd64.s", b"#include \"constants/included.h\"\n"),
        ("constants/included.h", &huge),
        ("native/unrelated.h", &huge),
    ]);

    assert!(confirmed_include(
        &output,
        "value_amd64.s",
        "constants/included.h"
    ));
    assert_eq!(
        output
            .gaps
            .iter()
            .map(|gap| (gap.path.as_str(), gap.reason.as_str()))
            .collect::<Vec<_>>(),
        [(
            "constants/included.h",
            "Go assembly header content is not materialized; its transitive #include directives were not inspected",
        )]
    );
}

#[test]
fn exhausting_the_source_budget_stops_retaining_content_and_reports_a_repository_gap() {
    let snapshot = tempfile::tempdir().unwrap();
    let root = snapshot.path();
    write(
        root,
        &[
            ("a.py", b"import b\n"),
            ("b.py", b"import c\n"),
            ("c.py", b"import a\n"),
        ],
    );
    let opened = crate::snapshot::Snapshot::open(root, None).unwrap();
    let tracked = opened
        .paths()
        .map(ToOwned::to_owned)
        .collect::<std::collections::BTreeSet<_>>();
    let mut graph = crate::model::GraphBuilder::default();

    let files = super::input_files(&opened, &[super::Adapter::Python], &tracked, &mut graph, 18);

    assert_eq!(
        files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        ["a.py", "b.py"]
    );
    let output = graph.finish(String::new(), Vec::new(), Vec::new());
    assert_eq!(output.gaps.len(), 1);
    assert_eq!(output.gaps[0].path, "");
    assert!(
        output.gaps[0]
            .reason
            .contains("stopped reading sources after 18 bytes")
    );
}
