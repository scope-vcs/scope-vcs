use super::tests::{analyze_rust, edge, fixture, gaps_for};
use crate::model::{EdgeKind, EdgePrecision};
use scope_domain::dependency_graph::{DependencyRoot, DependencyRootKind};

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

#[test]
fn explicit_targets_replace_auto_discovered_targets_with_the_same_name() {
    let root = fixture(&[
        (
            "Cargo.toml",
            "[package]\nname = \"demo\"\n\n[[bin]]\nname = \"demo\"\npath = \"cli.rs\"\n",
        ),
        ("cli.rs", "fn main() {}\n"),
        ("src/main.rs", "mod stale;\nfn main() {}\n"),
        ("src/stale.rs", "pub fn stale() {}\n"),
    ]);
    let output = analyze_rust(root.path());

    assert_eq!(
        edge(&output, "cargo:demo", "cli.rs", EdgeKind::PackageRoot),
        Some(EdgePrecision::Confirmed)
    );
    assert_eq!(
        edge(&output, "cargo:demo", "src/main.rs", EdgeKind::PackageRoot),
        None
    );
    assert_eq!(
        edge(&output, "src/main.rs", "src/stale.rs", EdgeKind::Module),
        None
    );
    assert!(!output.analyzed_files.contains(&"src/main.rs".to_owned()));
    assert_eq!(
        output.roots,
        [DependencyRoot::new(
            "cli.rs",
            DependencyRootKind::PackageEntry,
            "Cargo.toml#bin:demo",
        )]
    );
}

#[test]
fn cargo_targets_become_reachability_roots() {
    let root = fixture(&[
        ("Cargo.toml", "[package]\nname = \"acme\"\n"),
        ("build.rs", "fn main() {}\n"),
        ("src/lib.rs", "pub fn lib() {}\n"),
        ("src/main.rs", "fn main() {}\n"),
        ("src/bin/tool.rs", "fn main() {}\n"),
        ("tests/smoke.rs", "\n"),
        ("benches/speed/main.rs", "fn main() {}\n"),
        ("examples/demo.rs", "fn main() {}\n"),
    ]);
    let output = analyze_rust(root.path());

    use DependencyRootKind::{PackageEntry, Test};
    assert_eq!(
        output.roots,
        [
            ("benches/speed/main.rs", Test, "Cargo.toml#bench:speed"),
            ("build.rs", PackageEntry, "Cargo.toml#build"),
            ("examples/demo.rs", Test, "Cargo.toml#example:demo"),
            ("src/bin/tool.rs", PackageEntry, "Cargo.toml#bin:tool"),
            ("src/lib.rs", PackageEntry, "Cargo.toml#lib"),
            ("src/main.rs", PackageEntry, "Cargo.toml#bin:acme"),
            ("tests/smoke.rs", Test, "Cargo.toml#test:smoke"),
        ]
        .map(|(path, kind, source)| DependencyRoot::new(path, kind, source))
    );
}

#[test]
fn modules_declared_in_included_sources_resolve_beside_the_included_file() {
    let root = fixture(&[
        ("Cargo.toml", "[package]\nname = \"app\"\n"),
        (
            "src/main.rs",
            "include!(\"generated/part.rs\");\nfn main() {}\n",
        ),
        ("src/generated/part.rs", "mod nested;\n"),
        ("src/generated/nested.rs", "pub fn nested() {}\n"),
        ("src/nested.rs", "pub fn wrong() {}\n"),
    ]);
    let output = analyze_rust(root.path());

    assert_eq!(
        edge(
            &output,
            "src/generated/part.rs",
            "src/generated/nested.rs",
            EdgeKind::Module
        ),
        Some(EdgePrecision::Confirmed)
    );
    assert_eq!(
        edge(
            &output,
            "src/generated/part.rs",
            "src/nested.rs",
            EdgeKind::Module
        ),
        None
    );
    assert!(gaps_for(&output, "src/generated/part.rs").is_empty());
}

#[test]
fn derive_and_attribute_arguments_reference_crates() {
    let root = fixture(&[
        (
            "Cargo.toml",
            "[package]\nname = \"app\"\n\n[dependencies]\nserde = \"1\"\n",
        ),
        ("src/lib.rs", "#[derive(serde::Serialize)]\nstruct Model;\n"),
    ]);
    let output = analyze_rust(root.path());

    assert_eq!(
        edge(
            &output,
            "src/lib.rs",
            "cargo-external:serde",
            EdgeKind::CrateReference
        ),
        Some(EdgePrecision::Heuristic)
    );
}
