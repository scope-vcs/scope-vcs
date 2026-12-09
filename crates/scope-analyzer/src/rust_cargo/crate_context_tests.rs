use super::tests::{analyze_rust, edge, fixture};
use crate::model::{EdgeKind, EdgePrecision};
use scope_domain::{
    dependency_graph::{
        DependencyRoot, DependencyRootKind,
        FileReachabilityStatus::{NoKnownReferences, Reachable},
        ReachabilityProfile, RepositoryReachability, diff_dependency_graphs,
    },
    repo_config::{RepoConfig, RepoConfigFileRule},
    views::ZoneId,
};

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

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

    for (source, target, kind) in [
        ("src/lib.rs", dev, EdgeKind::TestCrateReference),
        ("src/external_tests.rs", dev, EdgeKind::TestCrateReference),
        ("src/main.rs", dev, EdgeKind::TestCrateReference),
        ("src/main.rs", "cargo:acme", EdgeKind::TestCrateReference),
        (
            "src/production.rs",
            "cargo-external:serde",
            EdgeKind::CrateReference,
        ),
    ] {
        assert_eq!(
            edge(&output, source, target, kind),
            heuristic,
            "{source} -> {target}"
        );
    }
    assert_eq!(
        edge(&output, "src/production.rs", dev, EdgeKind::CrateReference),
        None
    );
    assert_eq!(
        edge(
            &output,
            "src/lib.rs",
            "src/external_tests.rs",
            EdgeKind::TestModule
        ),
        Some(EdgePrecision::Confirmed)
    );
    assert_eq!(
        edge(&output, "src/lib.rs", "src/production.rs", EdgeKind::Module),
        Some(EdgePrecision::Confirmed)
    );
}

#[test]
fn test_only_modules_and_their_imports_are_reachable_only_in_the_all_profile() {
    let root = fixture(&[
        (
            "Cargo.toml",
            "[package]\nname = \"acme\"\n\n[dev-dependencies]\nfixtures = { path = \"fixtures\" }\n",
        ),
        (
            "src/lib.rs",
            "mod production;\n#[cfg(test)]\nmod tests;\n#[cfg(test)]\ninclude!(\"generated_tests.rs\");\n",
        ),
        ("src/production.rs", "pub fn production() {}\n"),
        ("src/tests.rs", "mod helper;\nuse fixtures::sample;\n"),
        ("src/tests/helper.rs", "pub fn helper() {}\n"),
        ("src/generated_tests.rs", "mod generated_helper;\n"),
        ("src/generated_helper.rs", "pub fn generated() {}\n"),
        ("fixtures/Cargo.toml", "[package]\nname = \"fixtures\"\n"),
        ("fixtures/src/lib.rs", "pub fn sample() {}\n"),
    ]);
    let output = analyze_rust(root.path());
    let confirmed = Some(EdgePrecision::Confirmed);

    for (source, target, kind) in [
        ("src/lib.rs", "src/production.rs", EdgeKind::Module),
        ("src/lib.rs", "src/tests.rs", EdgeKind::TestModule),
        (
            "src/lib.rs",
            "src/generated_tests.rs",
            EdgeKind::TestInclude,
        ),
        ("src/tests.rs", "src/tests/helper.rs", EdgeKind::TestModule),
        (
            "src/generated_tests.rs",
            "src/generated_helper.rs",
            EdgeKind::TestModule,
        ),
        ("cargo:acme", "cargo:fixtures", EdgeKind::DevDependency),
    ] {
        assert_eq!(
            edge(&output, source, target, kind),
            confirmed,
            "{source} -> {target}"
        );
    }
    assert_eq!(
        edge(
            &output,
            "src/tests.rs",
            "cargo:fixtures",
            EdgeKind::TestCrateReference
        ),
        Some(EdgePrecision::Heuristic)
    );

    let graph = output.to_dependency_graph(COMMIT);
    let production = graph.compute_reachability(&graph.roots, ReachabilityProfile::Production);
    let all = graph.compute_reachability(&graph.roots, ReachabilityProfile::All);
    let status = |reachability: &RepositoryReachability, path: &str| {
        reachability
            .entry(path)
            .unwrap_or_else(|| panic!("missing reachability for {path}"))
            .status
    };
    for path in ["src/lib.rs", "src/production.rs", "fixtures/src/lib.rs"] {
        assert_eq!(status(&all, path), Reachable, "{path}");
    }
    for path in ["src/lib.rs", "src/production.rs"] {
        assert_eq!(status(&production, path), Reachable, "{path}");
    }
    for path in [
        "src/tests.rs",
        "src/tests/helper.rs",
        "src/generated_tests.rs",
        "src/generated_helper.rs",
    ] {
        assert_eq!(status(&production, path), NoKnownReferences, "{path}");
        assert_eq!(status(&all, path), Reachable, "{path}");
    }
}

#[test]
fn crate_references_reach_only_the_library_target() {
    let root = fixture(&[
        ("Cargo.toml", "[package]\nname = \"acme\"\n"),
        ("build.rs", "fn main() {}\n"),
        ("src/lib.rs", "pub fn lib() {}\n"),
        ("src/main.rs", "fn main() { acme::lib(); }\n"),
        ("src/bin/tool.rs", "fn main() {}\n"),
        ("tests/smoke.rs", "mod support;\n"),
        ("tests/support/mod.rs", "pub fn helper() {}\n"),
        ("benches/speed/main.rs", "fn main() {}\n"),
        ("examples/demo.rs", "fn main() {}\n"),
        (
            "consumer/Cargo.toml",
            "[package]\nname = \"consumer\"\n\n[dependencies]\nacme = { path = \"..\" }\n",
        ),
        ("consumer/src/main.rs", "fn main() { acme::lib(); }\n"),
    ]);
    let output = analyze_rust(root.path());

    use DependencyRootKind::{PackageEntry, Test};
    assert_eq!(
        output.roots,
        [
            ("benches/speed/main.rs", Test, "Cargo.toml#bench:speed"),
            ("build.rs", PackageEntry, "Cargo.toml#build"),
            (
                "consumer/src/main.rs",
                PackageEntry,
                "consumer/Cargo.toml#bin:consumer",
            ),
            ("examples/demo.rs", Test, "Cargo.toml#example:demo"),
            ("src/bin/tool.rs", PackageEntry, "Cargo.toml#bin:tool"),
            ("src/lib.rs", PackageEntry, "Cargo.toml#lib"),
            ("src/main.rs", PackageEntry, "Cargo.toml#bin:acme"),
            ("tests/smoke.rs", Test, "Cargo.toml#test:smoke"),
        ]
        .map(|(path, kind, source)| DependencyRoot::new(path, kind, source))
    );
    let graph = output.to_dependency_graph(COMMIT);
    let production = graph.compute_reachability(&graph.roots, ReachabilityProfile::Production);
    let all = graph.compute_reachability(&graph.roots, ReachabilityProfile::All);
    let status = |reachability: &RepositoryReachability, path: &str| {
        reachability
            .entry(path)
            .unwrap_or_else(|| panic!("missing reachability for {path}"))
            .status
    };
    for path in ["src/lib.rs", "src/main.rs", "consumer/src/main.rs"] {
        assert_eq!(status(&production, path), Reachable, "{path}");
    }
    for path in [
        "tests/smoke.rs",
        "tests/support/mod.rs",
        "benches/speed/main.rs",
        "examples/demo.rs",
    ] {
        assert_eq!(status(&production, path), NoKnownReferences, "{path}");
        assert_eq!(status(&all, path), Reachable, "{path}");
    }
}

#[test]
fn unanalyzed_ancestors_do_not_claim_hidden_rust_crossings_were_resolved() {
    let manifest = "[package]\nname = \"acme\"\n";
    let lib = "mod outer;\n";
    let files = |manifest: &'static str, lib: &'static str| {
        fixture(&[
            ("Cargo.toml", manifest),
            ("src/lib.rs", lib),
            ("src/outer.rs", "mod secret;\n"),
            ("src/outer/secret.rs", "pub fn secret() {}\n"),
        ])
    };
    let base_root = files(manifest, lib);
    let base = analyze_rust(base_root.path()).to_dependency_graph(COMMIT);
    let mut config = RepoConfig::with_default_zone(ZoneId::parse("public").unwrap());
    config.files.rules.push(RepoConfigFileRule {
        path: "/src/outer/secret.rs".into(),
        zone: ZoneId::parse("private").unwrap(),
    });
    assert_eq!(base.crossings(&config, 10).unwrap().crossing_count, 1);

    for (head_manifest, head_lib) in [
        ("[package\nname = \"acme\"\n", lib),
        (manifest, "mod outer;\nfn broken( {\n"),
    ] {
        let head_root = files(head_manifest, head_lib);
        let head = analyze_rust(head_root.path()).to_dependency_graph(&"b".repeat(40));

        assert_eq!(head.crossings(&config, 10).unwrap().crossing_count, 0);
        let diff = diff_dependency_graphs(&base, &head, &config, &base.roots, &head.roots).unwrap();
        assert!(
            diff.resolved_crossings.is_empty(),
            "{head_manifest:?} {head_lib:?}"
        );
    }
}
