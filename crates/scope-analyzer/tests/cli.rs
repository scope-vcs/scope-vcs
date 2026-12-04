use scope_analyzer::model::{EdgeKind, EdgePrecision, Language, PolyglotOutput};
use scope_domain::{
    dependency_analysis::{
        DEPENDENCY_ANALYZER_VERSION, JS_TS_EXTRACTOR, RUST_EXTRACTOR, RUST_EXTRACTOR_VERSION,
    },
    dependency_graph::{
        DependencyEdgePrecision, DependencyGraph, DependencyNodeCoverage, DependencyNodeKind,
        DependencyRoot, DependencyRootKind, FileReachabilityStatus, ReachabilityProfile,
    },
    repo_config::{RepoConfig, RepoConfigFileRule},
    views::ViewId,
};
use std::{fs, io, path::Path, process::Command};

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

#[test]
fn binary_writes_polyglot_json_for_a_snapshot() {
    let root = tempfile::tempdir().expect("snapshot");
    fs::create_dir_all(root.path().join("src")).expect("src");
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname = \"solo\"\n",
    )
    .expect("manifest");
    fs::write(root.path().join("src/lib.rs"), "mod child;").expect("lib");
    fs::write(root.path().join("src/child.rs"), "").expect("child");
    fs::write(root.path().join("index.ts"), "import './util';").expect("index");
    fs::write(root.path().join("util.ts"), "export {};").expect("util");

    let output = Command::new(env!("CARGO_BIN_EXE_scope-analyzer"))
        .arg(root.path())
        .args(["--languages", "rust,js-ts"])
        .output()
        .expect("run analyzer");

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed: PolyglotOutput = serde_json::from_slice(&output.stdout).expect("json output");
    assert_eq!(parsed.languages, [Language::Rust, Language::JsTs]);
    assert!(parsed.edges.iter().any(|edge| edge.source == "src/lib.rs"
        && edge.target == "src/child.rs"
        && edge.kind == EdgeKind::Module
        && edge.precision == EdgePrecision::Confirmed));
    assert!(parsed.edges.iter().any(|edge| edge.source == "index.ts"
        && edge.target == "util.ts"
        && edge.kind == EdgeKind::SideEffectImport));
    assert!(
        parsed
            .unsupported_files
            .iter()
            .all(|path| !path.ends_with(".rs"))
    );
}

#[test]
fn binary_graph_keeps_javascript_entry_roots_for_reachability() {
    let root = tempfile::tempdir().expect("snapshot");
    fs::write(root.path().join("package.json"), r#"{"main":"index.ts"}"#).expect("package");
    fs::write(root.path().join("index.ts"), "import './util';").expect("index");
    fs::write(root.path().join("util.ts"), "export {};").expect("util");

    let output = Command::new(env!("CARGO_BIN_EXE_scope-analyzer"))
        .arg(root.path())
        .args(["--languages", "rust,js-ts"])
        .args(["--commit", COMMIT, "--format", "graph"])
        .output()
        .expect("run analyzer");

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let graph = DependencyGraph::from_bytes(&output.stdout).expect("valid graph");
    assert_eq!(
        graph.roots,
        [DependencyRoot::new(
            "index.ts",
            DependencyRootKind::PackageEntry,
            "package.json#main",
        )]
    );
}

#[test]
fn binary_graph_roots_make_rust_crates_reachable_beside_javascript() {
    let root = tempfile::tempdir().expect("snapshot");
    for directory in ["src/child", "scripts"] {
        fs::create_dir_all(root.path().join(directory)).expect("fixture directory");
    }
    for (path, contents) in [
        ("package.json", r#"{"main":"index.ts"}"#),
        ("index.ts", "import './util';"),
        ("util.ts", "export {};"),
        ("Cargo.toml", "[package]\nname = \"solo\"\n"),
        ("src/lib.rs", "mod child;\n"),
        ("src/child.rs", "mod grandchild;\n"),
        ("src/child/grandchild.rs", ""),
        ("src/unused.rs", ""),
        ("scripts/orphan.rs", "fn main() {}\n"),
    ] {
        fs::write(root.path().join(path), contents).expect("fixture");
    }

    let output = Command::new(env!("CARGO_BIN_EXE_scope-analyzer"))
        .arg(root.path())
        .args(["--languages", "rust,js-ts"])
        .args(["--commit", COMMIT, "--format", "graph"])
        .output()
        .expect("run analyzer");

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let graph = DependencyGraph::from_bytes(&output.stdout).expect("valid graph");
    assert_eq!(
        graph.roots,
        [
            DependencyRoot::new(
                "index.ts",
                DependencyRootKind::PackageEntry,
                "package.json#main"
            ),
            DependencyRoot::new(
                "src/lib.rs",
                DependencyRootKind::PackageEntry,
                "Cargo.toml#lib"
            ),
        ]
    );
    let reachability = graph.compute_reachability(&graph.roots, ReachabilityProfile::Production);
    for path in [
        "index.ts",
        "util.ts",
        "src/lib.rs",
        "src/child.rs",
        "src/child/grandchild.rs",
    ] {
        let entry = reachability
            .entry(path)
            .unwrap_or_else(|| panic!("missing reachability for {path}"));
        assert_eq!(entry.status, FileReachabilityStatus::Reachable, "{path}");
    }
    for path in ["src/unused.rs", "scripts/orphan.rs"] {
        let entry = reachability
            .entry(path)
            .unwrap_or_else(|| panic!("missing reachability for {path}"));
        assert_eq!(
            entry.status,
            FileReachabilityStatus::UnknownDueToGaps,
            "{path}"
        );
    }
}

#[test]
fn binary_rejects_unknown_languages() {
    let output = Command::new(env!("CARGO_BIN_EXE_scope-analyzer"))
        .args([".", "--languages", "cobol"])
        .output()
        .expect("run analyzer");

    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown language: cobol"));
}

fn write_polyglot_repository(root: &Path) -> io::Result<()> {
    for directory in ["src", "private", "web"] {
        fs::create_dir_all(root.join(directory))?;
    }
    for (path, contents) in [
        (
            "Cargo.toml",
            "[package]\nname = \"solo\"\n\n[dependencies]\nserde = \"1\"\n",
        ),
        (
            "src/lib.rs",
            "mod child;\nmod secret;\npub const DATA: &str = include_str!(\"../private/data.txt\");\n",
        ),
        ("src/child.rs", "use serde::Serialize;\n"),
        ("src/secret.rs", ""),
        ("private/data.txt", "hidden"),
        ("web/index.ts", "import './util';"),
        ("web/util.ts", "export {};"),
    ] {
        fs::write(root.join(path), contents)?;
    }
    Ok(())
}

fn private_config(public: ViewId, private: &ViewId) -> RepoConfig {
    let mut config = RepoConfig::with_default_view(public);
    for path in ["/private/**", "/src/secret.rs"] {
        config.files.rules.push(RepoConfigFileRule {
            path: path.into(),
            view: private.clone(),
        });
    }
    config
}

#[test]
fn binary_writes_a_validated_dependency_graph_for_a_polyglot_snapshot() {
    let root = tempfile::tempdir().expect("snapshot");
    write_polyglot_repository(root.path()).expect("fixture");
    let public = ViewId::parse("public").expect("public view");
    let private = ViewId::parse("private").expect("private view");

    let output = Command::new(env!("CARGO_BIN_EXE_scope-analyzer"))
        .arg(root.path())
        .args(["--commit", COMMIT, "--format", "graph"])
        .args(["--languages", "js-ts,rust"])
        .output()
        .expect("run analyzer");

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let graph = DependencyGraph::from_bytes(&output.stdout).expect("valid graph");
    graph.validate().expect("graph invariants");
    let node = |kind: DependencyNodeKind, key: &str| {
        let index = graph
            .node_index(kind, key)
            .unwrap_or_else(|| panic!("missing {kind:?} node {key}"));
        &graph.nodes[index]
    };
    assert_eq!(graph.commit_oid, COMMIT);
    assert_eq!(
        graph.extractor_versions.get(JS_TS_EXTRACTOR),
        Some(DEPENDENCY_ANALYZER_VERSION)
    );
    assert_eq!(
        graph.extractor_versions.get(RUST_EXTRACTOR),
        Some(RUST_EXTRACTOR_VERSION)
    );
    let lib = node(DependencyNodeKind::File, "src/lib.rs");
    assert_eq!(lib.coverage, DependencyNodeCoverage::Analyzed);
    assert_eq!(lib.language.as_deref(), Some("rust"));
    assert_eq!(
        node(DependencyNodeKind::Package, "cargo:solo").coverage,
        DependencyNodeCoverage::Package
    );
    assert_eq!(
        node(DependencyNodeKind::External, "cargo-external:serde").coverage,
        DependencyNodeCoverage::External
    );
    assert_eq!(
        node(DependencyNodeKind::File, "web/index.ts")
            .language
            .as_deref(),
        Some("typescript")
    );
    assert!(graph.gaps.iter().all(|gap| !gap.path.is_empty()));

    let matrix = graph
        .view_closure_matrix(&private_config(public.clone(), &private), 20)
        .expect("closure matrix");
    let crossing = matrix
        .cells
        .iter()
        .find(|cell| cell.source_label == public && cell.target_label == private)
        .expect("public to private cell");
    assert!(crossing.crossing);
    let mut crossed = crossing
        .sample_edges
        .iter()
        .map(|finding| (finding.source_path.as_str(), finding.target_path.as_str()))
        .collect::<Vec<_>>();
    crossed.sort_unstable();
    assert_eq!(
        crossed,
        [
            ("src/lib.rs", "private/data.txt"),
            ("src/lib.rs", "src/secret.rs")
        ]
    );
    assert_eq!(matrix.total_crossings, 2);
    assert!(
        graph
            .forward_precisions
            .contains(&DependencyEdgePrecision::Confirmed)
            && graph.forward_kinds.contains(&EdgeKind::Module)
            && graph.forward_kinds.contains(&EdgeKind::Include)
            && graph.forward_kinds.contains(&EdgeKind::SideEffectImport)
    );
}

#[test]
fn binary_requires_a_commit_for_graph_output() {
    let output = Command::new(env!("CARGO_BIN_EXE_scope-analyzer"))
        .args([".", "--format", "graph"])
        .output()
        .expect("run analyzer");

    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--format graph requires --commit"));
}
