use super::tests::{analyze_rust, edge, fixture, gaps_for};
use crate::model::{EdgeKind, EdgePrecision};

#[test]
fn unit_test_modules_resolve_dev_dependencies_that_production_code_cannot() {
    let root = fixture(&[
        (
            "Cargo.toml",
            "[package]\nname = \"acme\"\n\n[dependencies]\nserde = \"1\"\n\n[dev-dependencies]\npretty_assertions = \"1\"\n",
        ),
        (
            "src/lib.rs",
            "mod production;\n#[cfg(test)]\nmod external_tests;\n#[cfg(test)]\nmod tests {\n    use pretty_assertions::assert_eq;\n}\n",
        ),
        (
            "src/production.rs",
            "use serde::Serialize;\nuse pretty_assertions::assert_eq;\n",
        ),
        (
            "src/external_tests.rs",
            "use pretty_assertions::assert_ne;\n",
        ),
        (
            "src/main.rs",
            "fn main() {}\n#[cfg(all(test, unix))]\nmod tests {\n    use pretty_assertions::assert_eq;\n    use acme::production;\n}\n",
        ),
    ]);
    let output = analyze_rust(root.path());
    let heuristic = Some(EdgePrecision::Heuristic);
    let dev = "cargo-external:pretty_assertions";

    for (source, target) in [
        ("src/lib.rs", dev),
        ("src/external_tests.rs", dev),
        ("src/main.rs", dev),
        ("src/main.rs", "cargo:acme"),
        ("src/production.rs", "cargo-external:serde"),
    ] {
        assert_eq!(
            edge(&output, source, target, EdgeKind::CrateReference),
            heuristic,
            "{source} -> {target}"
        );
    }
    assert_eq!(
        edge(&output, "src/production.rs", dev, EdgeKind::CrateReference),
        None
    );
}

#[test]
fn included_rust_source_is_analyzed_in_the_including_module() {
    let root = fixture(&[
        (
            "Cargo.toml",
            "[package]\nname = \"generated\"\n\n[dependencies]\nserde = \"1\"\n",
        ),
        (
            "src/lib.rs",
            "include!(\"generated_part.rs\");\npub const TEMPLATE: &str = include_str!(\"template.rs\");\n",
        ),
        (
            "src/generated_part.rs",
            "extern crate serde;\npub const SQL: &str = include_str!(\"schema.sql\");\nmod nested_generated;\ninclude!(\"lib.rs\");\n",
        ),
        ("src/nested_generated.rs", "pub fn nested() {}\n"),
        ("src/schema.sql", "create table t ();\n"),
        ("src/template.rs", "extern crate undeclared_crate;\n"),
    ]);
    let output = analyze_rust(root.path());
    let confirmed = Some(EdgePrecision::Confirmed);

    for (source, target, kind) in [
        ("src/lib.rs", "src/generated_part.rs", EdgeKind::Include),
        ("src/lib.rs", "src/template.rs", EdgeKind::Include),
        ("src/generated_part.rs", "src/schema.sql", EdgeKind::Include),
        ("src/generated_part.rs", "src/lib.rs", EdgeKind::Include),
        (
            "src/generated_part.rs",
            "cargo-external:serde",
            EdgeKind::ExternCrate,
        ),
        (
            "src/generated_part.rs",
            "src/nested_generated.rs",
            EdgeKind::Module,
        ),
    ] {
        assert_eq!(
            edge(&output, source, target, kind),
            confirmed,
            "{source} -> {target}"
        );
    }
    for file in ["src/generated_part.rs", "src/nested_generated.rs"] {
        assert!(output.analyzed_files.contains(&file.to_owned()), "{file}");
    }
    assert!(
        !output
            .analyzed_files
            .contains(&"src/template.rs".to_owned())
    );
    assert!(gaps_for(&output, "src/template.rs").is_empty());
    assert!(gaps_for(&output, "src/generated_part.rs").is_empty());
}

#[test]
fn autolib_false_ignores_the_conventional_library_root() {
    let root = fixture(&[
        ("Cargo.toml", "[package]\nname = \"app\"\nautolib = false\n"),
        ("src/main.rs", "fn main() {}\n"),
        ("src/lib.rs", "mod hidden;\n"),
        ("src/hidden.rs", "pub fn hidden() {}\n"),
    ]);
    let output = analyze_rust(root.path());

    assert_eq!(
        edge(&output, "cargo:app", "src/main.rs", EdgeKind::PackageRoot),
        Some(EdgePrecision::Confirmed)
    );
    assert_eq!(
        edge(&output, "cargo:app", "src/lib.rs", EdgeKind::PackageRoot),
        None
    );
    assert_eq!(
        edge(&output, "src/lib.rs", "src/hidden.rs", EdgeKind::Module),
        None
    );
    assert!(!output.analyzed_files.contains(&"src/lib.rs".to_owned()));
}
