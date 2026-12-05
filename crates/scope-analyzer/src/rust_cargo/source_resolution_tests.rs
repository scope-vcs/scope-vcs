use super::tests::{analyze_rust, edge, fixture, gaps_for};
use crate::{
    analyze,
    model::{EdgeKind, EdgePrecision, Language},
};
use scope_dependency_analyzer::{SnapshotManifest, SnapshotManifestEntry, write_snapshot_manifest};
use std::fs;

const PACKAGE_MANIFEST: &str = "[package]\nname = \"generated\"\n";
const IMPLEMENTATION: &str =
    "pub fn message() -> &'static str {\n    include_str!(\"message.txt\")\n}\n";

#[test]
fn expression_position_inclusions_are_analyzed_as_expressions() {
    let root = fixture(&[
        ("Cargo.toml", PACKAGE_MANIFEST),
        (
            "src/lib.rs",
            "pub const TABLE: [&str; 1] = include!(\"table.rs\");\n",
        ),
        ("src/table.rs", "[include_str!(\"message.txt\")]\n"),
        ("src/message.txt", "hello\n"),
    ]);
    let output = analyze_rust(root.path());

    for (source, target) in [
        ("src/lib.rs", "src/table.rs"),
        ("src/table.rs", "src/message.txt"),
    ] {
        assert_eq!(
            edge(&output, source, target, EdgeKind::Include),
            Some(EdgePrecision::Confirmed),
            "{source} -> {target}"
        );
    }
    assert!(output.analyzed_files.contains(&"src/table.rs".to_owned()));
    assert!(output.gaps.is_empty(), "{:?}", output.gaps);
}

#[test]
fn module_files_that_are_only_expressions_remain_syntax_gaps() {
    let root = fixture(&[
        ("Cargo.toml", PACKAGE_MANIFEST),
        ("src/lib.rs", "mod table;\n"),
        ("src/table.rs", "[include_str!(\"message.txt\")]\n"),
        ("src/message.txt", "hello\n"),
    ]);
    let output = analyze_rust(root.path());

    assert!(
        gaps_for(&output, "src/table.rs")
            .iter()
            .any(|reason| reason.contains("Rust syntax error"))
    );
    assert_eq!(
        edge(
            &output,
            "src/table.rs",
            "src/message.txt",
            EdgeKind::Include
        ),
        None
    );
}

#[test]
fn inclusions_inside_unexpanded_macro_definitions_are_heuristic() {
    let root = fixture(&[
        ("Cargo.toml", PACKAGE_MANIFEST),
        (
            "src/lib.rs",
            "macro_rules! assets {\n    () => { (include_str!(\"present.txt\"), include_str!(\"absent.txt\")) };\n}\n",
        ),
        ("src/present.txt", "hello\n"),
    ]);
    let output = analyze_rust(root.path());

    assert_eq!(
        edge(&output, "src/lib.rs", "src/present.txt", EdgeKind::Include),
        Some(EdgePrecision::Heuristic)
    );
    assert!(output.gaps.is_empty(), "{:?}", output.gaps);
}

#[test]
fn rust_inclusions_are_analyzed_regardless_of_file_extension() {
    let root = fixture(&[
        ("Cargo.toml", PACKAGE_MANIFEST),
        ("src/lib.rs", "include!(\"implementation.inc\");\n"),
        ("src/implementation.inc", IMPLEMENTATION),
        ("src/message.txt", "hello\n"),
    ]);
    let output = analyze_rust(root.path());

    for (source, target) in [
        ("src/lib.rs", "src/implementation.inc"),
        ("src/implementation.inc", "src/message.txt"),
    ] {
        assert_eq!(
            edge(&output, source, target, EdgeKind::Include),
            Some(EdgePrecision::Confirmed),
            "{source} -> {target}"
        );
    }
    assert!(
        output
            .analyzed_files
            .contains(&"src/implementation.inc".to_owned())
    );
    assert!(output.gaps.is_empty(), "{:?}", output.gaps);
}

#[test]
fn an_unmaterialized_rust_inclusion_is_a_coverage_gap() {
    let root = fixture(&[
        ("Cargo.toml", PACKAGE_MANIFEST),
        ("src/lib.rs", "include!(\"implementation.inc\");\n"),
    ]);
    let manifest_dir = tempfile::tempdir().expect("manifest directory");
    let manifest_path = manifest_dir.path().join("manifest.json");
    let materialized = |path: &str| SnapshotManifestEntry {
        path: path.to_owned(),
        size_bytes: fs::metadata(root.path().join(path))
            .expect("fixture metadata")
            .len(),
        materialized: true,
    };
    write_snapshot_manifest(
        &manifest_path,
        &SnapshotManifest {
            files: vec![
                materialized("Cargo.toml"),
                materialized("src/lib.rs"),
                SnapshotManifestEntry {
                    path: "src/implementation.inc".to_owned(),
                    size_bytes: IMPLEMENTATION.len() as u64,
                    materialized: false,
                },
            ],
        },
    )
    .expect("manifest");

    let output = analyze(root.path(), Some(&manifest_path), &[Language::Rust]);

    assert_eq!(
        edge(
            &output,
            "src/lib.rs",
            "src/implementation.inc",
            EdgeKind::Include
        ),
        Some(EdgePrecision::Confirmed)
    );
    assert!(
        gaps_for(&output, "src/implementation.inc")
            .iter()
            .any(|reason| reason.contains("not materialized"))
    );
}

#[test]
fn inline_path_modules_resolve_against_the_containing_source_directory() {
    let root = fixture(&[
        ("Cargo.toml", PACKAGE_MANIFEST),
        (
            "src/lib.rs",
            "mod flat;\nmod outer;\nmod owner;\nmod deep;\n",
        ),
        (
            "src/flat.rs",
            "#[path = \"alt\"]\nmod inline {\n    mod child;\n}\n",
        ),
        ("src/alt/child.rs", "pub fn child() {}\n"),
        ("src/flat/alt/child.rs", "pub fn decoy() {}\n"),
        (
            "src/outer.rs",
            "mod wrapper {\n    #[path = \"alt\"]\n    mod inner {\n        mod child;\n    }\n}\n",
        ),
        ("src/outer/wrapper/alt/child.rs", "pub fn child() {}\n"),
        (
            "src/owner/mod.rs",
            "#[path = \"alt\"]\nmod inline {\n    mod child;\n}\n",
        ),
        ("src/owner/alt/child.rs", "pub fn child() {}\n"),
        (
            "src/deep.rs",
            "#[path = \"deep_alt\"]\nmod inline {\n    mod nested {\n        mod leaf;\n    }\n}\n",
        ),
        ("src/deep_alt/nested/leaf.rs", "pub fn leaf() {}\n"),
    ]);
    let output = analyze_rust(root.path());

    for (source, target) in [
        ("src/flat.rs", "src/alt/child.rs"),
        ("src/outer.rs", "src/outer/wrapper/alt/child.rs"),
        ("src/owner/mod.rs", "src/owner/alt/child.rs"),
        ("src/deep.rs", "src/deep_alt/nested/leaf.rs"),
    ] {
        assert_eq!(
            edge(&output, source, target, EdgeKind::Module),
            Some(EdgePrecision::Confirmed),
            "{source} -> {target}"
        );
    }
    assert_eq!(
        edge(
            &output,
            "src/flat.rs",
            "src/flat/alt/child.rs",
            EdgeKind::Module
        ),
        None
    );
    assert!(output.gaps.is_empty(), "{:?}", output.gaps);
}
