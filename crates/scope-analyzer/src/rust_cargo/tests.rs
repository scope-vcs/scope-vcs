use crate::{
    analyze,
    model::{EdgeKind, EdgePrecision, Language, NodeKind, PolyglotOutput},
};
use std::{fs, path::Path};
use tempfile::TempDir;

pub(super) fn fixture(files: &[(&str, &str)]) -> TempDir {
    let root = tempfile::tempdir().expect("temporary snapshot");
    for (path, contents) in files {
        let absolute = root.path().join(path);
        fs::create_dir_all(absolute.parent().expect("fixture parent")).expect("fixture directory");
        fs::write(absolute, contents).expect("fixture file");
    }
    root
}

pub(super) fn analyze_rust(root: &Path) -> PolyglotOutput {
    analyze(root, None, &[Language::Rust])
}

pub(super) fn edge(
    output: &PolyglotOutput,
    source: &str,
    target: &str,
    kind: EdgeKind,
) -> Option<EdgePrecision> {
    output
        .edges
        .iter()
        .find(|edge| edge.source == source && edge.target == target && edge.kind == kind)
        .map(|edge| edge.precision)
}

pub(super) fn gaps_for<'a>(output: &'a PolyglotOutput, path: &str) -> Vec<&'a str> {
    output
        .gaps
        .iter()
        .filter(|gap| gap.path == path)
        .map(|gap| gap.reason.as_str())
        .collect()
}

const WORKSPACE_MANIFEST: &str = r#"
[workspace]
members = [
    "crates/*",
    "tools/cli",
]
exclude = ["crates/excluded"]
default-members = ["crates/*", "tools/cli"]
resolver = "2"

[workspace.dependencies]
serde = { version = "1", features = ["derive"] }
core_lib = { package = "acme-core", path = "crates/core" }
"#;

const CORE_MANIFEST: &str = r#"
[package]
name = "acme-core"
version = "0.1.0"
build = "build.rs"

[dependencies]
serde.workspace = true

[build-dependencies]
cc = "1"

[dev-dependencies.pretty_assertions]
version = "1"
"#;

const CORE_LIB: &str = r#"
pub mod flat;
pub mod nested;
mod inline_parent {
    pub mod leaf;
}
#[path = "custom.rs"]
mod alt;
use serde::Serialize;
pub const SCHEMA: &str = include_str!("../data/schema.sql");
pub const LOGO: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/logo.bin"));
"#;

const APP_MANIFEST: &str = r#"
[package]
name = "acme-app"
version = "0.1.0"

[[bin]]
name = "acme"
path = "src/entry.rs"

[dependencies]
core_lib = { workspace = true }
renamed = { package = "acme-util", path = "../util" }
anyhow = "1"
"#;

fn workspace_fixture() -> TempDir {
    fixture(&[
        ("Cargo.toml", WORKSPACE_MANIFEST),
        ("crates/core/Cargo.toml", CORE_MANIFEST),
        ("crates/core/build.rs", "fn main() { cc::Build::new(); }"),
        ("crates/core/src/lib.rs", CORE_LIB),
        (
            "crates/core/src/flat.rs",
            "pub mod deeper;\nmod inner { mod leaf2; }",
        ),
        ("crates/core/src/flat/deeper.rs", "pub fn deeper() {}"),
        ("crates/core/src/flat/inner/leaf2.rs", "fn leaf2() {}"),
        ("crates/core/src/nested/mod.rs", "pub fn nested() {}"),
        ("crates/core/src/inline_parent/leaf.rs", "fn leaf() {}"),
        ("crates/core/src/custom.rs", "mod sibling;"),
        ("crates/core/src/sibling.rs", "fn sibling() {}"),
        ("crates/core/data/schema.sql", "create table t ();"),
        ("crates/core/assets/logo.bin", "logo"),
        (
            "crates/core/tests/integration.rs",
            "use acme_core::SCHEMA;\nuse pretty_assertions::assert_eq;",
        ),
        ("crates/app/Cargo.toml", APP_MANIFEST),
        (
            "crates/app/src/entry.rs",
            "mod broken;\nmod good;\nuse core_lib::flat;\nfn main() { let _ = anyhow::Ok(()); }",
        ),
        ("crates/app/src/broken.rs", "fn broken( {"),
        ("crates/app/src/good.rs", "use renamed::helper;"),
        (
            "crates/util/Cargo.toml",
            "[package]\nname = \"acme-util\"\n\n[lib]\nname = \"util_lib\"\npath = \"src/util.rs\"\n",
        ),
        ("crates/util/src/util.rs", "pub fn helper() {}"),
        (
            "crates/excluded/Cargo.toml",
            "[package]\nname = \"excluded\"\n",
        ),
        (
            "tools/cli/Cargo.toml",
            "[package]\nname = \"acme-cli\"\n\n[dependencies]\nacme-core = { path = \"../../crates/core\" }\n",
        ),
        (
            "tools/cli/src/main.rs",
            "extern crate acme_core;\nfn main() { acme_core::flat::deeper::deeper(); }",
        ),
    ])
}

#[test]
fn cargo_workspace_resolves_packages_and_dependencies() {
    let root = workspace_fixture();
    let output = analyze_rust(root.path());

    for (id, kind) in [
        ("cargo:acme-core", NodeKind::Package),
        ("cargo:acme-app", NodeKind::Package),
        ("cargo:acme-util", NodeKind::Package),
        ("cargo:acme-cli", NodeKind::Package),
        ("cargo:excluded", NodeKind::Package),
        ("cargo-external:serde", NodeKind::External),
        ("cargo-external:anyhow", NodeKind::External),
        ("cargo-external:cc", NodeKind::External),
        ("cargo-external:pretty_assertions", NodeKind::External),
    ] {
        assert!(
            output
                .nodes
                .iter()
                .any(|node| node.id == id && node.kind == kind),
            "missing node {id}"
        );
    }
    let confirmed = Some(EdgePrecision::Confirmed);
    for (source, target, kind) in [
        ("cargo:acme-app", "cargo:acme-core", EdgeKind::Dependency),
        ("cargo:acme-app", "cargo:acme-util", EdgeKind::Dependency),
        (
            "cargo:acme-app",
            "cargo-external:anyhow",
            EdgeKind::Dependency,
        ),
        (
            "cargo:acme-core",
            "cargo-external:serde",
            EdgeKind::Dependency,
        ),
        (
            "cargo:acme-core",
            "cargo-external:cc",
            EdgeKind::BuildDependency,
        ),
        (
            "cargo:acme-core",
            "cargo-external:pretty_assertions",
            EdgeKind::DevDependency,
        ),
        ("cargo:acme-cli", "cargo:acme-core", EdgeKind::Dependency),
        (
            "cargo:acme-core",
            "crates/core/src/lib.rs",
            EdgeKind::PackageRoot,
        ),
        (
            "cargo:acme-util",
            "crates/util/src/util.rs",
            EdgeKind::PackageRoot,
        ),
    ] {
        assert_eq!(
            edge(&output, source, target, kind),
            confirmed,
            "{source} -> {target}"
        );
    }
    for (source, target) in [
        ("cargo:acme-core", "crates/core/build.rs"),
        ("cargo:acme-core", "crates/core/tests/integration.rs"),
        ("cargo:acme-app", "crates/app/src/entry.rs"),
    ] {
        assert_eq!(
            edge(&output, source, target, EdgeKind::PackageRoot),
            None,
            "{source} -> {target}"
        );
    }
    assert!(
        output.gaps.iter().all(|gap| gap.path != "Cargo.toml"),
        "{:?}",
        output.gaps
    );
    assert!(
        output
            .analyzed_files
            .contains(&"crates/core/Cargo.toml".to_owned())
    );
}

#[test]
fn module_tree_follows_out_of_line_inline_and_path_modules() {
    let root = workspace_fixture();
    let output = analyze_rust(root.path());
    let confirmed = Some(EdgePrecision::Confirmed);

    for (source, target) in [
        ("crates/core/src/lib.rs", "crates/core/src/flat.rs"),
        ("crates/core/src/flat.rs", "crates/core/src/flat/deeper.rs"),
        (
            "crates/core/src/flat.rs",
            "crates/core/src/flat/inner/leaf2.rs",
        ),
        ("crates/core/src/lib.rs", "crates/core/src/nested/mod.rs"),
        (
            "crates/core/src/lib.rs",
            "crates/core/src/inline_parent/leaf.rs",
        ),
        ("crates/core/src/lib.rs", "crates/core/src/custom.rs"),
        ("crates/core/src/custom.rs", "crates/core/src/sibling.rs"),
    ] {
        assert_eq!(
            edge(&output, source, target, EdgeKind::Module),
            confirmed,
            "{source} -> {target}"
        );
    }
    for target in ["crates/core/data/schema.sql", "crates/core/assets/logo.bin"] {
        assert_eq!(
            edge(&output, "crates/core/src/lib.rs", target, EdgeKind::Include),
            confirmed,
            "{target}"
        );
    }
}

#[test]
fn syntax_error_becomes_a_gap_without_dropping_other_edges() {
    let root = workspace_fixture();
    let output = analyze_rust(root.path());

    let broken = gaps_for(&output, "crates/app/src/broken.rs");
    assert!(
        broken
            .iter()
            .any(|reason| reason.contains("Rust syntax error")),
        "{broken:?}"
    );
    assert!(
        !output
            .analyzed_files
            .contains(&"crates/app/src/broken.rs".to_owned())
    );
    assert_eq!(
        edge(
            &output,
            "crates/app/src/entry.rs",
            "crates/app/src/broken.rs",
            EdgeKind::Module
        ),
        Some(EdgePrecision::Confirmed)
    );
    assert_eq!(
        edge(
            &output,
            "crates/app/src/entry.rs",
            "crates/app/src/good.rs",
            EdgeKind::Module
        ),
        Some(EdgePrecision::Confirmed)
    );
    assert!(
        output
            .analyzed_files
            .contains(&"crates/app/src/good.rs".to_owned())
    );
}

#[cfg(unix)]
#[test]
fn walking_does_not_follow_symbolic_links() {
    let root = fixture(&[
        ("Cargo.toml", "[package]\nname = \"solo\"\n"),
        ("src/lib.rs", "mod linked;"),
        ("outside.rs", "fn outside() {}"),
    ]);
    std::os::unix::fs::symlink(
        root.path().join("outside.rs"),
        root.path().join("src/linked.rs"),
    )
    .expect("symlink");

    let output = analyze_rust(root.path());

    assert!(!gaps_for(&output, "src/linked.rs").is_empty());
    assert!(!output.analyzed_files.contains(&"src/linked.rs".to_owned()));
}

#[test]
fn cfg_test_locals_and_expressions_stay_in_test_only_scope() {
    let root = fixture(&[
        (
            "Cargo.toml",
            "[workspace]\nmembers = [\"app\", \"devhelper\"]\n",
        ),
        (
            "app/Cargo.toml",
            "[package]\nname = \"app\"\n[dev-dependencies]\ndevhelper = { path = \"../devhelper\" }\n",
        ),
        (
            "app/src/lib.rs",
            concat!(
                "pub fn run() {\n",
                "    #[cfg(test)]\n",
                "    let _ = (include_str!(\"local_fixture.txt\"), devhelper::mark());\n",
                "    #[cfg(test)]\n",
                "    {\n",
                "        let _ = include_str!(\"expr_fixture.txt\");\n",
                "    }\n",
                "}\n",
            ),
        ),
        ("app/src/local_fixture.txt", "local\n"),
        ("app/src/expr_fixture.txt", "expr\n"),
        ("devhelper/Cargo.toml", "[package]\nname = \"devhelper\"\n"),
        ("devhelper/src/lib.rs", "pub fn mark() {}\n"),
    ]);

    let output = analyze_rust(root.path());

    assert_eq!(
        edge(
            &output,
            "app/src/lib.rs",
            "app/src/local_fixture.txt",
            EdgeKind::Include
        ),
        None
    );
    assert_eq!(
        edge(
            &output,
            "app/src/lib.rs",
            "app/src/expr_fixture.txt",
            EdgeKind::Include
        ),
        None
    );
    assert_eq!(
        edge(
            &output,
            "app/src/lib.rs",
            "app/src/local_fixture.txt",
            EdgeKind::Include.in_test_code(),
        ),
        Some(EdgePrecision::Confirmed)
    );
    assert_eq!(
        edge(
            &output,
            "app/src/lib.rs",
            "app/src/expr_fixture.txt",
            EdgeKind::Include.in_test_code(),
        ),
        Some(EdgePrecision::Confirmed)
    );
    assert_eq!(
        edge(
            &output,
            "app/src/lib.rs",
            "cargo:devhelper",
            EdgeKind::CrateReference.in_test_code(),
        ),
        Some(EdgePrecision::Heuristic)
    );
}
