use super::{cargo_manifest, toml};
use crate::{
    analyze,
    model::{EdgeKind, EdgePrecision, Language, NodeKind, PolyglotOutput},
};
use scope_dependency_analyzer::{SnapshotManifest, SnapshotManifestEntry, write_snapshot_manifest};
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
fn source_crate_references_resolve_against_target_dependencies() {
    let root = workspace_fixture();
    let output = analyze_rust(root.path());
    let reference = EdgeKind::CrateReference;

    for (source, target, kind, precision) in [
        (
            "crates/core/src/lib.rs",
            "cargo-external:serde",
            reference,
            EdgePrecision::Heuristic,
        ),
        (
            "crates/core/build.rs",
            "cargo-external:cc",
            reference,
            EdgePrecision::Heuristic,
        ),
        (
            "crates/core/tests/integration.rs",
            "cargo:acme-core",
            reference,
            EdgePrecision::Heuristic,
        ),
        (
            "crates/core/tests/integration.rs",
            "cargo-external:pretty_assertions",
            reference,
            EdgePrecision::Heuristic,
        ),
        (
            "crates/app/src/entry.rs",
            "cargo:acme-core",
            reference,
            EdgePrecision::Heuristic,
        ),
        (
            "crates/app/src/entry.rs",
            "cargo-external:anyhow",
            reference,
            EdgePrecision::Heuristic,
        ),
        (
            "crates/app/src/good.rs",
            "cargo:acme-util",
            reference,
            EdgePrecision::Heuristic,
        ),
        (
            "tools/cli/src/main.rs",
            "cargo:acme-core",
            EdgeKind::ExternCrate,
            EdgePrecision::Confirmed,
        ),
    ] {
        assert_eq!(
            edge(&output, source, target, kind),
            Some(precision),
            "{source} -> {target}"
        );
    }
    assert_eq!(
        edge(
            &output,
            "crates/core/src/lib.rs",
            "cargo-external:pretty_assertions",
            reference
        ),
        None
    );
    assert_eq!(
        edge(
            &output,
            "crates/core/src/lib.rs",
            "cargo-external:cc",
            reference
        ),
        None
    );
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

#[test]
fn unresolvable_declarations_are_reported_as_gaps() {
    let root = fixture(&[
        (
            "Cargo.toml",
            "[package]\nname = \"solo\"\n\n[workspace]\nmembers = [\"missing\"]\n",
        ),
        (
            "src/lib.rs",
            "#[path = concat!(\"a\", \".rs\")]\nmod computed;\nmod absent;\nmod twice;\nconst DATA: &str = include_str!(DATA_PATH);\nconst GONE: &str = include_str!(\"gone.txt\");\nmacro_rules! declare { () => { mod hidden; }; }\nextern crate undeclared;",
        ),
        ("src/twice.rs", ""),
        ("src/twice/mod.rs", ""),
        ("Broken.toml", ""),
        ("bad/Cargo.toml", "[package\nname = \"bad\""),
    ]);
    let output = analyze_rust(root.path());

    let lib = gaps_for(&output, "src/lib.rs");
    for expected in [
        "non-literal #[path]",
        "Module absent has no source file",
        "Module twice is ambiguous",
        "include_str! uses a non-literal path",
        "Included file is missing from the snapshot: src/gone.txt",
        "module declared inside a macro invocation",
        "extern crate undeclared is not a declared Cargo dependency",
    ] {
        assert!(
            lib.iter().any(|reason| reason.contains(expected)),
            "{expected}: {lib:?}"
        );
    }
    assert!(
        gaps_for(&output, "Cargo.toml")
            .iter()
            .any(|reason| reason.contains("missing/Cargo.toml"))
    );
    assert!(gaps_for(&output, "bad/Cargo.toml").iter().any(|reason| {
        reason.starts_with("Cargo manifest was not analyzed: invalid TOML at line 1")
    }));
}

#[test]
fn manifest_snapshots_keep_tracked_target_modules_and_skip_unmaterialized_sources() {
    let root = fixture(&[
        ("Cargo.toml", "[package]\nname = \"solo\"\n"),
        ("src/lib.rs", "mod lazy;\nmod target;"),
        ("src/target/mod.rs", "mod triple;"),
        ("src/target/triple.rs", "pub fn triple() {}"),
    ]);
    let manifest_dir = tempfile::tempdir().expect("manifest directory");
    let manifest_path = manifest_dir.path().join("manifest.json");
    let entry = |path: &str, materialized: bool| SnapshotManifestEntry {
        path: path.to_owned(),
        size_bytes: if materialized {
            fs::metadata(root.path().join(path))
                .expect("fixture metadata")
                .len()
        } else {
            12
        },
        materialized,
    };
    write_snapshot_manifest(
        &manifest_path,
        &SnapshotManifest {
            files: vec![
                entry("Cargo.toml", true),
                entry("src/lib.rs", true),
                entry("src/lazy.rs", false),
                entry("src/target/mod.rs", true),
                entry("src/target/triple.rs", true),
            ],
        },
    )
    .expect("manifest");

    let output = analyze(root.path(), Some(&manifest_path), &[Language::Rust]);

    assert_eq!(
        edge(&output, "src/lib.rs", "src/lazy.rs", EdgeKind::Module),
        Some(EdgePrecision::Confirmed)
    );
    assert!(
        gaps_for(&output, "src/lazy.rs")
            .iter()
            .any(|reason| reason.contains("not materialized"))
    );
    assert_target_module_analyzed(&output);
}

#[test]
fn walking_skips_cargo_build_output_but_not_source_modules_named_target() {
    let root = fixture(&[
        ("Cargo.toml", "[package]\nname = \"solo\"\n"),
        ("src/lib.rs", "mod target;"),
        ("src/target/mod.rs", "mod triple;"),
        ("src/target/triple.rs", "pub fn triple() {}"),
        (
            "target/package/solo-0.1.0/Cargo.toml",
            "[package]\nname = \"solo\"\n",
        ),
        ("target/package/solo-0.1.0/src/lib.rs", "mod stale;"),
        ("nested/Cargo.toml", "[package]\nname = \"nested\"\n"),
        ("nested/src/lib.rs", ""),
        (
            "nested/target/package/nested-0.1.0/Cargo.toml",
            "[package]\nname = \"nested\"\n",
        ),
    ]);

    let output = analyze_rust(root.path());

    assert_target_module_analyzed(&output);
    assert!(output.gaps.is_empty(), "{:?}", output.gaps);
    assert!(
        output
            .analyzed_files
            .iter()
            .all(|path| !path.starts_with("target/") && !path.starts_with("nested/target/"))
    );
}

fn assert_target_module_analyzed(output: &PolyglotOutput) {
    for (source, target) in [
        ("src/lib.rs", "src/target/mod.rs"),
        ("src/target/mod.rs", "src/target/triple.rs"),
    ] {
        assert_eq!(
            edge(output, source, target, EdgeKind::Module),
            Some(EdgePrecision::Confirmed),
            "{source} -> {target}"
        );
    }
    for path in ["src/lib.rs", "src/target/mod.rs"] {
        assert!(gaps_for(output, path).is_empty(), "{path}");
    }
    assert!(
        output
            .analyzed_files
            .contains(&"src/target/triple.rs".to_owned())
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
fn toml_parser_handles_cargo_syntax() {
    let source = r#"
title = "quoted \"value\" \u00e9"
literal = 'C:\path'
multi = """
first \
  second"""
raw = '''
keep \n'''
"dotted key".inner = 1
[table . sub]
array = [
    "one", # trailing
    'two',
]
inline = { a = { b = true }, c.d = false }
[[bin]]
name = "first"
[[bin]]
name = "second"
"#;
    let table = toml::parse(source).expect("toml");

    assert_eq!(table["title"].as_str(), Some("quoted \"value\" \u{e9}"));
    assert_eq!(table["literal"].as_str(), Some("C:\\path"));
    assert_eq!(table["multi"].as_str(), Some("first second"));
    assert_eq!(table["raw"].as_str(), Some("keep \\n"));
    let sub = table["table"].as_table().expect("table")["sub"]
        .as_table()
        .expect("sub");
    assert_eq!(sub["array"].as_array().map(<[_]>::len), Some(2));
    let inline = sub["inline"].as_table().expect("inline");
    assert_eq!(
        inline["a"].as_table().expect("a")["b"].as_bool(),
        Some(true)
    );
    assert_eq!(
        inline["c"].as_table().expect("c")["d"].as_bool(),
        Some(false)
    );
    assert_eq!(table["bin"].as_array().map(<[_]>::len), Some(2));
    assert!(toml::parse("a = 1\na = 2").is_err());
}

#[test]
fn manifest_parser_reads_targets_and_dependency_forms() {
    let manifest = cargo_manifest::parse_manifest(
        r#"
[package]
name = "demo"
autobins = false
build = false

[lib]
path = "lib/root.rs"

[target.'cfg(unix)'.dependencies]
libc = "0.2"

[dependencies]
local = { path = "../local", package = "local-pkg" }
inherited = { workspace = true }
"#,
    )
    .expect("manifest");
    let package = manifest.package.expect("package");

    assert!(!package.auto.bins);
    assert_eq!(package.build, cargo_manifest::BuildScript::Disabled);
    assert_eq!(
        package.lib.and_then(|lib| lib.path).as_deref(),
        Some("lib/root.rs")
    );
    let keys: Vec<&str> = package
        .dependencies
        .iter()
        .map(|(_, spec)| spec.key.as_str())
        .collect();
    assert_eq!(keys, ["inherited", "local", "libc"]);
    assert!(
        cargo_manifest::parse_manifest(
            "[dependencies]\nx = { workspace = true, path = \"y\" }\n[package]\nname = \"z\""
        )
        .is_err()
    );
}

#[test]
fn dogfood_scope_workspace_manifests() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let repository = fs::canonicalize(repository).expect("repository root");
    let mut files = vec![manifest_entry(&repository, "Cargo.toml")];
    for directory in ["crates/scope-domain", "crates/scope-postgres", "api"] {
        collect_repository_files(&repository, directory, &mut files);
    }
    let manifest_dir = tempfile::tempdir().expect("manifest directory");
    let manifest_path = manifest_dir.path().join("manifest.json");
    write_snapshot_manifest(&manifest_path, &SnapshotManifest { files }).expect("manifest");

    let output = analyze(&repository, Some(&manifest_path), &[Language::Rust]);

    let confirmed = Some(EdgePrecision::Confirmed);
    for (source, target, kind) in [
        ("cargo:api", "cargo:scope-domain", EdgeKind::Dependency),
        ("cargo:api", "cargo:scope-postgres", EdgeKind::Dependency),
        (
            "cargo:scope-postgres",
            "cargo:scope-domain",
            EdgeKind::Dependency,
        ),
        (
            "cargo:scope-domain",
            "crates/scope-domain/src/lib.rs",
            EdgeKind::PackageRoot,
        ),
        (
            "crates/scope-domain/src/lib.rs",
            "crates/scope-domain/src/dependency_analysis.rs",
            EdgeKind::Module,
        ),
    ] {
        assert_eq!(
            edge(&output, source, target, kind),
            confirmed,
            "{source} -> {target}"
        );
    }
    assert!(output.edges.iter().any(|edge| {
        edge.source.starts_with("crates/scope-postgres/")
            && edge.target == "cargo:scope-domain"
            && edge.kind == EdgeKind::CrateReference
    }));
    let source_gaps: Vec<_> = output
        .gaps
        .iter()
        .filter(|gap| {
            gap.path.ends_with(".rs")
                && !gap
                    .reason
                    .starts_with("Included file is missing from the snapshot: cli/")
        })
        .collect();
    assert!(source_gaps.is_empty(), "{source_gaps:?}");
    assert!(output.analyzed_files.len() > 50);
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

fn manifest_entry(root: &Path, path: &str) -> SnapshotManifestEntry {
    SnapshotManifestEntry {
        path: path.to_owned(),
        size_bytes: fs::symlink_metadata(root.join(path))
            .expect("metadata")
            .len(),
        materialized: true,
    }
}

fn collect_repository_files(root: &Path, directory: &str, files: &mut Vec<SnapshotManifestEntry>) {
    let mut entries: Vec<_> = fs::read_dir(root.join(directory))
        .expect("repository directory")
        .map(|entry| entry.expect("repository entry"))
        .collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = format!("{directory}/{name}");
        let file_type = entry.file_type().expect("file type");
        if file_type.is_dir() && !matches!(name.as_str(), "target" | "node_modules" | ".git") {
            collect_repository_files(root, &path, files);
        } else if file_type.is_file() {
            files.push(manifest_entry(root, &path));
        }
    }
}
