use super::tests::{analyze_rust, edge, fixture, gaps_for};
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
fn test_attributed_functions_are_test_only_without_a_cfg_test_wrapper() {
    let root = fixture(&[
        (
            "Cargo.toml",
            "[package]\nname = \"acme\"\n\n[dev-dependencies]\ndev_helper = { path = \"dev_helper\" }\ntokio = { path = \"tokio\" }\n",
        ),
        (
            "src/lib.rs",
            "pub fn production() {}\n#[test]\nfn sample() {\n    let _ = include_str!(\"fixture.txt\");\n    dev_helper::check();\n}\n#[tokio::test]\nasync fn asynchronous() {\n    let _ = include_str!(\"async_fixture.txt\");\n}\n#[core::prelude::v1::bench]\nfn measured() {\n    let _ = include_str!(\"bench_fixture.txt\");\n}\n",
        ),
        ("src/fixture.txt", "fixture\n"),
        ("src/async_fixture.txt", "fixture\n"),
        ("src/bench_fixture.txt", "fixture\n"),
        (
            "dev_helper/Cargo.toml",
            "[package]\nname = \"dev_helper\"\n",
        ),
        ("dev_helper/src/lib.rs", "pub fn check() {}\n"),
        ("tokio/Cargo.toml", "[package]\nname = \"tokio\"\n"),
        ("tokio/src/lib.rs", "pub use core::prelude::v1::test;\n"),
    ]);
    let output = analyze_rust(root.path());
    let fixtures = [
        "src/fixture.txt",
        "src/async_fixture.txt",
        "src/bench_fixture.txt",
    ];

    for fixture in fixtures {
        assert_eq!(
            edge(&output, "src/lib.rs", fixture, EdgeKind::TestInclude),
            Some(EdgePrecision::Confirmed),
            "{fixture}"
        );
        assert_eq!(
            edge(&output, "src/lib.rs", fixture, EdgeKind::Include),
            None,
            "{fixture}"
        );
    }
    for dependency in ["cargo:dev_helper", "cargo:tokio"] {
        assert_eq!(
            edge(
                &output,
                "src/lib.rs",
                dependency,
                EdgeKind::TestCrateReference
            ),
            Some(EdgePrecision::Heuristic),
            "{dependency}"
        );
        assert_eq!(
            edge(&output, "src/lib.rs", dependency, EdgeKind::CrateReference),
            None,
            "{dependency}"
        );
    }

    let graph = output.to_dependency_graph(COMMIT);
    let production = graph.compute_reachability(&graph.roots, ReachabilityProfile::Production);
    let all = graph.compute_reachability(&graph.roots, ReachabilityProfile::All);
    let status = |reachability: &RepositoryReachability, path: &str| {
        reachability
            .entry(path)
            .unwrap_or_else(|| panic!("missing reachability for {path}"))
            .status
    };
    assert_eq!(status(&production, "src/lib.rs"), Reachable);
    for path in fixtures {
        assert_ne!(status(&production, path), Reachable, "{path}");
        assert_eq!(status(&all, path), Reachable, "{path}");
    }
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

    assert!(output.analyzed_files.contains(&"src/main.rs".to_owned()));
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

    assert!(output.analyzed_files.contains(&"cli.rs".to_owned()));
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
