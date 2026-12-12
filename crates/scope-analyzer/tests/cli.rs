use scope_analyzer::model::{EdgeKind, EdgePrecision, Language, PolyglotOutput};
use scope_dependency_analyzer::{SnapshotManifest, SnapshotManifestEntry, write_snapshot_manifest};
use scope_domain::{
    dependency_analysis::{
        DEPENDENCY_ANALYZER_VERSION, GO_EXTRACTOR, GO_EXTRACTOR_VERSION, JS_TS_EXTRACTOR,
        PATH_REF_EXTRACTOR, PATH_REF_EXTRACTOR_VERSION, PYTHON_EXTRACTOR, PYTHON_EXTRACTOR_VERSION,
        RUST_EXTRACTOR, RUST_EXTRACTOR_VERSION,
    },
    dependency_graph::{
        DependencyEdgePrecision, DependencyGraph, DependencyNode, DependencyNodeCoverage,
        DependencyNodeKind, DependencyRoot, DependencyRootKind, FileReachabilityStatus,
        ReachabilityProfile,
    },
    repo_config::{RepoConfig, RepoConfigFileRule},
    views::ZoneId,
};
use std::{fs, io, path::Path, process::Command};

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

const RUST_AND_TS_REPOSITORY: &[(&str, &str)] = &[
    ("Cargo.toml", "[package]\nname = \"solo\"\n"),
    ("src/lib.rs", "mod child;"),
    ("src/child.rs", ""),
    ("index.ts", "import './util';"),
    ("util.ts", "export {};"),
];

const PRIVATE_DATA_REPOSITORY: &[(&str, &str)] = &[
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
];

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

fn analyzer() -> Command {
    Command::new(env!("CARGO_BIN_EXE_scope-analyzer"))
}

fn successful_stdout(command: &mut Command) -> Result<Vec<u8>, String> {
    let output = command.output().map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    Ok(output.stdout)
}

fn run_graph(
    root: &Path,
    manifest: Option<&Path>,
    languages: Option<&str>,
) -> Result<DependencyGraph, String> {
    let mut command = analyzer();
    command.arg(root);
    if let Some(manifest) = manifest {
        command.arg("--manifest").arg(manifest);
    }
    command.args(["--commit", COMMIT, "--format", "graph"]);
    if let Some(languages) = languages {
        command.args(["--languages", languages]);
    }
    let graph = DependencyGraph::from_bytes(&successful_stdout(&mut command)?)
        .map_err(|error| format!("{error:?}"))?;
    graph.validate().map_err(|error| format!("{error:?}"))?;
    Ok(graph)
}

fn node<'a>(graph: &'a DependencyGraph, kind: DependencyNodeKind, key: &str) -> &'a DependencyNode {
    let index = graph
        .node_index(kind, key)
        .unwrap_or_else(|| panic!("missing {kind:?} node {key}"));
    &graph.nodes[index]
}

fn public_to_private_crossings(
    graph: &DependencyGraph,
    private_paths: &[&str],
) -> Result<(Vec<(String, String)>, usize), String> {
    let zone = |name| ZoneId::parse(name).map_err(|error| format!("{error:?}"));
    let (public, private) = (zone("public")?, zone("private")?);
    let mut config = RepoConfig::with_default_zone(public.clone());
    for path in private_paths {
        config.files.rules.push(RepoConfigFileRule {
            path: (*path).into(),
            zone: private.clone(),
        });
    }
    let matrix = graph
        .view_closure_matrix(&config, 20)
        .map_err(|error| format!("{error:?}"))?;
    let crossing = matrix
        .cells
        .iter()
        .find(|cell| cell.source_label == public && cell.target_label == private && cell.crossing)
        .ok_or("missing crossing public to private cell")?;
    let mut crossed = crossing
        .sample_edges
        .iter()
        .map(|finding| (finding.source_path.clone(), finding.target_path.clone()))
        .collect::<Vec<_>>();
    crossed.sort_unstable();
    Ok((crossed, matrix.total_crossings))
}

fn pairs(pairs: &[(String, String)]) -> Vec<(&str, &str)> {
    pairs
        .iter()
        .map(|(source, target)| (source.as_str(), target.as_str()))
        .collect()
}

#[test]
fn binary_writes_polyglot_json_for_a_snapshot() {
    let root = tempfile::tempdir().expect("snapshot");
    write_repository(root.path(), RUST_AND_TS_REPOSITORY).expect("fixture");

    let stdout = successful_stdout(
        analyzer()
            .arg(root.path())
            .args(["--languages", "rust,js-ts"]),
    )
    .expect("analyzer output");

    let parsed: PolyglotOutput = serde_json::from_slice(&stdout).expect("json output");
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
fn binary_rejects_unknown_languages() {
    let output = analyzer()
        .args([".", "--languages", "cobol"])
        .output()
        .expect("run analyzer");

    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown language: cobol"));
}

#[test]
fn binary_writes_a_validated_dependency_graph_for_a_polyglot_snapshot() {
    let root = tempfile::tempdir().expect("snapshot");
    write_repository(root.path(), PRIVATE_DATA_REPOSITORY).expect("fixture");

    let graph = run_graph(root.path(), None, Some("js-ts,rust")).expect("graph");

    assert_eq!(graph.commit_oid, COMMIT);
    assert_eq!(
        graph.extractor_versions.get(JS_TS_EXTRACTOR),
        Some(DEPENDENCY_ANALYZER_VERSION)
    );
    assert_eq!(
        graph.extractor_versions.get(RUST_EXTRACTOR),
        Some(RUST_EXTRACTOR_VERSION)
    );
    let lib = node(&graph, DependencyNodeKind::File, "src/lib.rs");
    assert_eq!(lib.coverage, DependencyNodeCoverage::Analyzed);
    assert_eq!(lib.language.as_deref(), Some("rust"));
    assert_eq!(
        node(&graph, DependencyNodeKind::Package, "cargo:solo").coverage,
        DependencyNodeCoverage::Package
    );
    assert_eq!(
        node(&graph, DependencyNodeKind::External, "cargo-external:serde").coverage,
        DependencyNodeCoverage::External
    );
    assert_eq!(
        node(&graph, DependencyNodeKind::File, "web/index.ts")
            .language
            .as_deref(),
        Some("typescript")
    );
    assert!(graph.gaps.iter().all(|gap| !gap.path.is_empty()));

    let (crossed, total) = public_to_private_crossings(&graph, &["/private/**", "/src/secret.rs"])
        .expect("public to private crossings");
    assert_eq!(
        pairs(&crossed),
        [
            ("src/lib.rs", "private/data.txt"),
            ("src/lib.rs", "src/secret.rs")
        ]
    );
    assert_eq!(total, 2);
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
fn binary_graphs_a_mixed_repository_with_heuristic_keep_alive_references() {
    let directory = tempfile::tempdir().expect("snapshot");
    let root = directory.path().join("source");
    let files = write_repository(&root, MIXED_REPOSITORY).expect("fixture");
    let manifest = directory.path().join("manifest.json");
    write_snapshot_manifest(&manifest, &SnapshotManifest { files }).expect("manifest");

    let graph = run_graph(
        &root,
        Some(&manifest),
        Some("js-ts,rust,python,go,path-refs"),
    )
    .expect("explicit languages graph");
    assert_eq!(
        graph,
        run_graph(&root, Some(&manifest), None).expect("default languages graph"),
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
    for (path, language) in [
        ("src/lib.rs", "rust"),
        ("web/index.ts", "typescript"),
        ("python/src/pyapp/main.py", "python"),
        ("go/main.go", "go"),
        ("Dockerfile", "dockerfile"),
    ] {
        let file = node(&graph, DependencyNodeKind::File, path);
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
        assert_eq!(
            node(&graph, kind, key).language.as_deref(),
            Some(language),
            "{key}"
        );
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

    let (crossed, total) = public_to_private_crossings(
        &graph,
        &[
            "/scripts/**",
            "/go/internal/**",
            "/go/secret/**",
            "/go/lib/lib_test.go",
            "/go/testkit/**",
            "/python/src/pyapp/secret_store.py",
            "/python/src/pyapp/sub/__init__.py",
            "/tools/helper.py",
        ],
    )
    .expect("public to private crossings");
    assert_eq!(
        pairs(&crossed),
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
    assert_eq!(total, 5);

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
