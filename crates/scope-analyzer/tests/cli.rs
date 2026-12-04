use scope_analyzer::model::{EdgeKind, EdgePrecision, Language, PolyglotOutput};
use scope_dependency_analyzer::{SnapshotManifest, SnapshotManifestEntry, write_snapshot_manifest};
use scope_domain::{
    dependency_analysis::{
        DEPENDENCY_ANALYZER_VERSION, GO_EXTRACTOR, GO_EXTRACTOR_VERSION, JS_TS_EXTRACTOR,
        PATH_REF_EXTRACTOR, PATH_REF_EXTRACTOR_VERSION, PYTHON_EXTRACTOR, PYTHON_EXTRACTOR_VERSION,
        RUST_EXTRACTOR, RUST_EXTRACTOR_VERSION,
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

const MIXED_REPOSITORY: &[(&str, &str)] = &[
    (
        "Cargo.toml",
        "[package]\nname = \"solo\"\n\n[dependencies]\nserde = \"1\"\n",
    ),
    ("src/lib.rs", "mod child;\n"),
    ("src/child.rs", "use serde::Serialize;\n"),
    ("web/index.ts", "import './util';"),
    ("web/util.ts", "export {};"),
    ("python/pyproject.toml", "[project]\nname = \"pyapp\"\n"),
    ("python/src/pyapp/__init__.py", "from pyapp import boot\n"),
    ("python/src/pyapp/boot.py", ""),
    ("python/src/pyapp/__main__.py", "import pyapp.sub.child\n"),
    ("python/src/pyapp/sub/__init__.py", ""),
    ("python/src/pyapp/sub/child.py", ""),
    (
        "python/src/pyapp/main.py",
        "import requests\nimport pyapp.plugins\nfrom pyapp import secret_store\n",
    ),
    ("python/src/pyapp/secret_store.py", "TOKEN = 1\n"),
    ("python/src/pyapp/plugins/csv_export.py", ""),
    ("go/go.mod", "module example.com/svc\n"),
    (
        "go/main.go",
        "package main\n\nimport (\n\t\"fmt\"\n\t\"example.com/svc/internal/vault\"\n\t\"example.com/svc/lib\"\n)\n",
    ),
    ("go/lib/lib.go", "package lib\n"),
    (
        "go/lib/_scratch.go",
        "package lib\n\nimport \"example.com/svc/secret\"\n",
    ),
    (
        "go/lib/.hidden.go",
        "package lib\n\nimport \"example.com/svc/secret\"\n",
    ),
    (
        "go/_main.go",
        "package main\n\nimport \"example.com/svc/secret\"\n",
    ),
    ("go/secret/secret.go", "package secret\n"),
    (
        "go/lib/lib_test.go",
        "package lib\n\nimport \"example.com/svc/testkit\"\n",
    ),
    (
        "go/lib/ext_test.go",
        "package lib_test\n\nimport \"example.com/svc/lib\"\n",
    ),
    ("go/testkit/kit.go", "package testkit\n"),
    ("go/helper.go", "package main\n"),
    ("go/internal/vault/vault.go", "package vault\n"),
    ("go/internal/vault/keys.go", "package vault\n"),
    (
        "Dockerfile",
        "FROM alpine\nCOPY ./scripts/deploy.sh /deploy.sh\nCOPY ./tools/main.py /main.py\nRUN /deploy.sh\n",
    ),
    ("scripts/deploy.sh", "echo deploy\n"),
    ("tools/main.py", "import helper\n"),
    ("tools/helper.py", "TOKEN = 2\n"),
];

fn write_repository(
    root: &Path,
    repository: &[(&str, &str)],
) -> io::Result<Vec<SnapshotManifestEntry>> {
    repository
        .iter()
        .map(|(path, contents)| {
            let absolute = root.join(path);
            fs::create_dir_all(
                absolute
                    .parent()
                    .ok_or_else(|| io::Error::other("fixture parent"))?,
            )?;
            fs::write(&absolute, contents)?;
            Ok(SnapshotManifestEntry {
                path: (*path).to_owned(),
                size_bytes: contents.len() as u64,
                materialized: true,
            })
        })
        .collect()
}

fn mixed_config(public: ViewId, private: &ViewId) -> RepoConfig {
    let mut config = RepoConfig::with_default_view(public);
    for path in [
        "/scripts/**",
        "/go/internal/**",
        "/go/secret/**",
        "/go/lib/lib_test.go",
        "/go/testkit/**",
        "/python/src/pyapp/secret_store.py",
        "/python/src/pyapp/sub/__init__.py",
        "/tools/helper.py",
    ] {
        config.files.rules.push(RepoConfigFileRule {
            path: path.into(),
            view: private.clone(),
        });
    }
    config
}

fn run_graph(
    root: &Path,
    manifest: &Path,
    languages: Option<&str>,
) -> Result<DependencyGraph, String> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_scope-analyzer"));
    command
        .arg(root)
        .arg("--manifest")
        .arg(manifest)
        .args(["--commit", COMMIT, "--format", "graph"]);
    if let Some(languages) = languages {
        command.args(["--languages", languages]);
    }
    let output = command.output().map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    DependencyGraph::from_bytes(&output.stdout).map_err(|error| error.to_string())
}

#[test]
fn binary_graphs_a_mixed_repository_with_heuristic_keep_alive_references() {
    let directory = tempfile::tempdir().expect("snapshot");
    let root = directory.path().join("source");
    let files = write_repository(&root, MIXED_REPOSITORY).expect("fixture");
    let manifest = directory.path().join("manifest.json");
    write_snapshot_manifest(&manifest, &SnapshotManifest { files }).expect("manifest");

    let graph = run_graph(&root, &manifest, Some("js-ts,rust,python,go,path-refs"))
        .expect("explicit languages graph");
    graph.validate().expect("graph invariants");
    assert_eq!(
        graph,
        run_graph(&root, &manifest, None).expect("default languages graph"),
        "omitting --languages runs every analyzer"
    );
    for (extractor, version) in [
        (JS_TS_EXTRACTOR, DEPENDENCY_ANALYZER_VERSION),
        (RUST_EXTRACTOR, RUST_EXTRACTOR_VERSION),
        (PYTHON_EXTRACTOR, PYTHON_EXTRACTOR_VERSION),
        (GO_EXTRACTOR, GO_EXTRACTOR_VERSION),
        (PATH_REF_EXTRACTOR, PATH_REF_EXTRACTOR_VERSION),
    ] {
        assert_eq!(graph.extractor_versions.get(extractor), Some(version));
    }
    let node = |kind: DependencyNodeKind, key: &str| {
        let index = graph
            .node_index(kind, key)
            .unwrap_or_else(|| panic!("missing {kind:?} node {key}"));
        &graph.nodes[index]
    };
    for (path, language) in [
        ("src/lib.rs", "rust"),
        ("web/index.ts", "typescript"),
        ("python/src/pyapp/main.py", "python"),
        ("go/main.go", "go"),
        ("Dockerfile", "dockerfile"),
    ] {
        let file = node(DependencyNodeKind::File, path);
        assert_eq!(file.coverage, DependencyNodeCoverage::Analyzed, "{path}");
        assert_eq!(file.language.as_deref(), Some(language), "{path}");
    }
    for (kind, key, language) in [
        (DependencyNodeKind::Package, "cargo:solo", RUST_EXTRACTOR),
        (
            DependencyNodeKind::Package,
            "py:python/src/pyapp/plugins",
            PYTHON_EXTRACTOR,
        ),
        (
            DependencyNodeKind::Package,
            "go:go/internal/vault",
            GO_EXTRACTOR,
        ),
        (
            DependencyNodeKind::External,
            "cargo-external:serde",
            RUST_EXTRACTOR,
        ),
        (
            DependencyNodeKind::External,
            "py-external:requests",
            PYTHON_EXTRACTOR,
        ),
        (
            DependencyNodeKind::External,
            "go-external:fmt",
            GO_EXTRACTOR,
        ),
    ] {
        assert_eq!(node(kind, key).language.as_deref(), Some(language), "{key}");
    }
    let dockerfile = graph
        .direct_dependencies("Dockerfile")
        .expect("Dockerfile node");
    assert!(
        dockerfile
            .iter()
            .any(|neighbor| neighbor.key == "scripts/deploy.sh"
                && neighbor.edge_kind == EdgeKind::ConfigReference
                && neighbor.precision == DependencyEdgePrecision::Heuristic)
    );

    let public = ViewId::parse("public").expect("public view");
    let private = ViewId::parse("private").expect("private view");
    let matrix = graph
        .view_closure_matrix(&mixed_config(public.clone(), &private), 20)
        .expect("closure matrix");
    let crossing = matrix
        .cells
        .iter()
        .find(|cell| cell.source_label == public && cell.target_label == private)
        .expect("public to private cell");
    let mut crossed = crossing
        .sample_edges
        .iter()
        .map(|finding| (finding.source_path.as_str(), finding.target_path.as_str()))
        .collect::<Vec<_>>();
    crossed.sort_unstable();
    assert_eq!(
        crossed,
        [
            ("go/main.go", "go/internal/vault/keys.go"),
            ("go/main.go", "go/internal/vault/vault.go"),
            (
                "python/src/pyapp/__main__.py",
                "python/src/pyapp/sub/__init__.py"
            ),
            (
                "python/src/pyapp/main.py",
                "python/src/pyapp/secret_store.py"
            ),
            ("tools/main.py", "tools/helper.py"),
        ]
    );
    assert_eq!(matrix.total_crossings, 5);

    for (path, source) in [
        ("Dockerfile", "container build file convention"),
        ("go/helper.go", "go package main"),
        ("go/main.go", "go package main"),
    ] {
        assert!(
            graph.roots.contains(&DependencyRoot::new(
                path,
                DependencyRootKind::PackageEntry,
                source,
            )),
            "{path}"
        );
    }
    let reachability = graph.compute_reachability(&graph.roots, ReachabilityProfile::Production);
    let status = |path: &str| reachability.entry(path).expect(path).status;
    for path in [
        "Dockerfile",
        "go/main.go",
        "go/helper.go",
        "go/internal/vault/keys.go",
        "go/lib/lib.go",
        "python/src/pyapp/__init__.py",
        "python/src/pyapp/boot.py",
        "python/src/pyapp/sub/__init__.py",
        "python/src/pyapp/sub/child.py",
    ] {
        assert_eq!(status(path), FileReachabilityStatus::Reachable, "{path}");
    }
    let everything = graph.compute_reachability(&graph.roots, ReachabilityProfile::All);
    for path in [
        "go/lib/_scratch.go",
        "go/lib/.hidden.go",
        "go/_main.go",
        "go/secret/secret.go",
    ] {
        assert!(!graph.roots.iter().any(|root| root.path == path), "{path}");
        assert_ne!(
            everything.entry(path).map(|entry| entry.status),
            Some(FileReachabilityStatus::Reachable),
            "{path}"
        );
    }
    for path in [
        "go/lib/lib_test.go",
        "go/lib/ext_test.go",
        "go/testkit/kit.go",
    ] {
        assert_ne!(status(path), FileReachabilityStatus::Reachable, "{path}");
        assert_eq!(
            everything.entry(path).expect(path).status,
            FileReachabilityStatus::Reachable,
            "{path}"
        );
    }
    let deploy = reachability
        .entry("scripts/deploy.sh")
        .expect("deploy script entry");
    assert_eq!(deploy.status, FileReachabilityStatus::Reachable);
    assert_eq!(deploy.witness_path, ["Dockerfile", "scripts/deploy.sh"]);
    let helper = reachability
        .entry("tools/helper.py")
        .expect("script sibling entry");
    assert_eq!(helper.status, FileReachabilityStatus::Reachable);
    assert_eq!(
        helper.witness_path,
        ["Dockerfile", "tools/main.py", "tools/helper.py"]
    );
}

#[test]
fn binary_graph_reaches_package_initializers_from_python_module_entry_points() {
    let directory = tempfile::tempdir().expect("snapshot");
    let root = directory.path().join("source");
    let files = write_repository(
        &root,
        &[
            ("pkg/__main__.py", ""),
            ("pkg/__init__.py", "from . import boot\n"),
            ("pkg/boot.py", ""),
        ],
    )
    .expect("fixture");
    let manifest = directory.path().join("manifest.json");
    write_snapshot_manifest(&manifest, &SnapshotManifest { files }).expect("manifest");

    let graph = run_graph(&root, &manifest, None).expect("graph");
    graph.validate().expect("graph invariants");

    let reachability = graph.compute_reachability(&graph.roots, ReachabilityProfile::Production);
    for path in ["pkg/__main__.py", "pkg/__init__.py", "pkg/boot.py"] {
        assert_eq!(
            reachability.entry(path).expect(path).status,
            FileReachabilityStatus::Reachable,
            "{path}"
        );
    }
    assert_eq!(
        reachability
            .entry("pkg/boot.py")
            .expect("boot")
            .witness_path,
        ["pkg/__main__.py", "pkg/__init__.py", "pkg/boot.py"]
    );
}

#[test]
fn binary_graph_reaches_package_initializers_from_python_test_roots_only_under_the_all_profile() {
    let directory = tempfile::tempdir().expect("snapshot");
    let root = directory.path().join("source");
    let files = write_repository(
        &root,
        &[
            ("pkg/test_example.py", ""),
            ("pkg/__init__.py", "import boot\n"),
            ("boot.py", ""),
        ],
    )
    .expect("fixture");
    let manifest = directory.path().join("manifest.json");
    write_snapshot_manifest(&manifest, &SnapshotManifest { files }).expect("manifest");

    let graph = run_graph(&root, &manifest, None).expect("graph");
    graph.validate().expect("graph invariants");

    let production = graph.compute_reachability(&graph.roots, ReachabilityProfile::Production);
    let everything = graph.compute_reachability(&graph.roots, ReachabilityProfile::All);
    for path in ["pkg/__init__.py", "boot.py"] {
        assert_ne!(
            production.entry(path).expect(path).status,
            FileReachabilityStatus::Reachable,
            "{path}"
        );
        assert_eq!(
            everything.entry(path).expect(path).status,
            FileReachabilityStatus::Reachable,
            "{path}"
        );
    }
    assert_eq!(
        everything.entry("boot.py").expect("boot").witness_path,
        ["pkg/test_example.py", "pkg/__init__.py", "boot.py"]
    );
}

#[test]
fn binary_graph_reaches_go_embedded_assets_and_skips_build_ignored_generators() {
    let directory = tempfile::tempdir().expect("snapshot");
    let root = directory.path().join("source");
    let files = write_repository(
        &root,
        &[
            ("go.mod", "module example.com/app\n"),
            (
                "main.go",
                "package main\n\nimport (\n\t_ \"embed\"\n\t\"example.com/app/lib\"\n)\n\n//go:embed assets/index.html\nvar index string\n",
            ),
            ("assets/index.html", "<html></html>\n"),
            ("lib/lib.go", "package lib\n"),
            (
                "lib/generate.go",
                "//go:build ignore\n\npackage main\n\nimport \"example.com/app/tools/gen\"\n",
            ),
            ("tools/gen/gen.go", "package gen\n"),
        ],
    )
    .expect("fixture");
    let manifest = directory.path().join("manifest.json");
    write_snapshot_manifest(&manifest, &SnapshotManifest { files }).expect("manifest");

    let graph = run_graph(&root, &manifest, None).expect("graph");
    graph.validate().expect("graph invariants");

    let main = graph.direct_dependencies("main.go").expect("main.go node");
    assert!(
        main.iter()
            .any(|neighbor| neighbor.key == "assets/index.html"
                && neighbor.edge_kind == EdgeKind::Include
                && neighbor.precision == DependencyEdgePrecision::Confirmed)
    );
    assert!(
        graph
            .roots
            .iter()
            .all(|root| root.path != "lib/generate.go")
    );
    let reachability = graph.compute_reachability(&graph.roots, ReachabilityProfile::Production);
    let status = |path: &str| reachability.entry(path).map(|entry| entry.status);
    for path in ["main.go", "assets/index.html", "lib/lib.go"] {
        assert_eq!(
            status(path),
            Some(FileReachabilityStatus::Reachable),
            "{path}"
        );
    }
    for path in ["lib/generate.go", "tools/gen/gen.go"] {
        assert_ne!(
            status(path),
            Some(FileReachabilityStatus::Reachable),
            "{path}"
        );
    }

    let public = ViewId::parse("public").expect("public view");
    let private = ViewId::parse("private").expect("private view");
    let mut config = RepoConfig::with_default_view(public.clone());
    for path in ["/assets/**", "/tools/**"] {
        config.files.rules.push(RepoConfigFileRule {
            path: path.into(),
            view: private.clone(),
        });
    }
    let matrix = graph
        .view_closure_matrix(&config, 20)
        .expect("closure matrix");
    let crossing = matrix
        .cells
        .iter()
        .find(|cell| cell.source_label == public && cell.target_label == private)
        .expect("public to private cell");
    let mut crossed = crossing
        .sample_edges
        .iter()
        .map(|finding| (finding.source_path.as_str(), finding.target_path.as_str()))
        .collect::<Vec<_>>();
    crossed.sort_unstable();
    assert_eq!(
        crossed,
        [
            ("lib/generate.go", "tools/gen/gen.go"),
            ("main.go", "assets/index.html")
        ]
    );
    assert_eq!(matrix.total_crossings, 2);
}
