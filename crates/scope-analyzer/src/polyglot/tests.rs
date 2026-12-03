use crate::{
    analyze,
    model::{EdgeKind, EdgePrecision, Language, NodeKind, PolyglotOutput},
};
use scope_dependency_analyzer::{SnapshotManifest, SnapshotManifestEntry, write_snapshot_manifest};
use scope_domain::{
    dependency_analysis::is_analyzer_input,
    dependency_graph::{DependencyRoot, DependencyRootKind},
};
use scope_polyglot_adapters::{is_go_input, is_python_input, scans_path_references};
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
    assert_eq!(
        node_kind(&output, "go:example.com/svc"),
        Some(NodeKind::Package)
    );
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
        precision("main.go", "go:example.com/svc", EdgeKind::PackageMember),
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
