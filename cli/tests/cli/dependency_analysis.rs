use crate::support::TempDir;
use scope_cli::{local_dependency_analysis::analyze_snapshot_with, progress::CancellationToken};
use scope_domain::{
    dependency_graph::DependencyGraph,
    views::{Views, ZoneId},
};
use std::{fs, path::Path};

fn analyze(files: &[(&str, &str)]) -> anyhow::Result<DependencyGraph> {
    let snapshot = TempDir::new("dependency-analysis");
    for (path, contents) in files {
        let path = snapshot.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    analyze_snapshot_with(
        Path::new(env!("CARGO_BIN_EXE_scope")),
        snapshot.path(),
        "commit",
        &CancellationToken::new(),
    )
}

#[test]
fn analyzer_child_finds_broken_imports_in_every_supported_language() {
    let graph = analyze(&[
        ("web/index.ts", "import '../internal/client';\n"),
        ("internal/client.ts", "export const secret = 1;\n"),
        ("go.mod", "module example.com/app\n\ngo 1.22\n"),
        (
            "cmd/main.go",
            "package main\n\nimport \"example.com/app/internal/keys\"\n\nfunc main() { keys.Load() }\n",
        ),
        ("internal/keys/keys.go", "package keys\n\nfunc Load() {}\n"),
        ("Cargo.toml", "[package]\nname = \"app\"\n"),
        (
            "src/lib.rs",
            "#[path = \"../internal/vault.rs\"]\nmod vault;\n",
        ),
        ("internal/vault.rs", "pub fn open() {}\n"),
        ("tool.py", "import internal.token\n"),
        ("internal/__init__.py", ""),
        ("internal/token.py", "value = 1\n"),
    ])
    .unwrap();
    let views: Views = serde_json::from_value(serde_json::json!({
        "zones": ["public", "private"],
        "views": [
            {"id": "public", "name": "Public", "zones": ["public"], "readers": "anyone"},
            {"id": "private", "name": "Private", "zones": "all", "readers": "assigned"},
        ],
    }))
    .unwrap();
    let zone = |name| ZoneId::parse(name).unwrap();

    let crossings = graph
        .crossings_by_zone(
            &views,
            |path| {
                zone(if path.as_str().starts_with("/internal/") {
                    "private"
                } else {
                    "public"
                })
            },
            100,
        )
        .unwrap();

    let found = crossings
        .findings
        .iter()
        .map(|finding| (finding.source_path.as_str(), finding.target_path.as_str()))
        .collect::<Vec<_>>();
    for expected in [
        ("web/index.ts", "internal/client.ts"),
        ("cmd/main.go", "internal/keys/keys.go"),
        ("src/lib.rs", "internal/vault.rs"),
        ("tool.py", "internal/token.py"),
    ] {
        assert!(found.contains(&expected), "{expected:?} missing: {found:?}");
    }
    assert!(graph.gaps.is_empty(), "{:?}", graph.gaps);
}

#[test]
fn deeply_nested_source_fails_the_analysis_without_aborting_the_cli() {
    let depth = 200_000;
    let nested = format!(
        "export const value = {}1{};\n",
        "(".repeat(depth),
        ")".repeat(depth)
    );

    let error = analyze(&[("src/nested.ts", &nested)]).unwrap_err();

    assert!(
        format!("{error:#}").contains("Dependency analyzer failed"),
        "{error:#}"
    );
}
