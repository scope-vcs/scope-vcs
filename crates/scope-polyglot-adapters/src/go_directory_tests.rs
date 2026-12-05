use crate::{tests::*, *};
use std::collections::BTreeSet;

#[test]
fn go_ignores_dot_and_underscore_prefixed_source_files() {
    let main = "main.go";
    let lib = "lib/lib.go";
    let (files, tracked) = snapshot(&[
        ("go.mod", "module example.com/app\n"),
        (main, "package main\n\nimport \"example.com/app/lib\"\n"),
        (lib, "package lib\n"),
        (
            "lib/_scratch.go",
            "package lib\n\nimport \"example.com/app/secret\"\n",
        ),
        (
            "lib/.hidden.go",
            "package lib\n\nimport \"example.com/app/secret\"\n",
        ),
        ("lib/_scratch_test.go", "package lib\n"),
        ("secret/secret.go", "package secret\n"),
        ("_main.go", "package main\n"),
        (".main.go", "package main\n"),
        ("_tools/gen.go", "package main\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    let member = |path, key| {
        [
            edge(file(path), package(key), AdapterEdgeKind::PackageMember),
            edge(package(key), file(path), AdapterEdgeKind::PackageMember),
        ]
    };
    let mut expected = BTreeSet::from([import(main, package("go:lib"))]);
    expected.extend(member(main, "go:."));
    expected.extend(member(lib, "go:lib"));
    expected.extend(member("secret/secret.go", "go:secret"));
    assert_eq!(result.edges, expected);
    assert_eq!(
        result
            .entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>(),
        [main]
    );
    for ignored in [
        "lib/_scratch.go",
        "lib/.hidden.go",
        "lib/_scratch_test.go",
        "_main.go",
        ".main.go",
    ] {
        assert!(!is_go_input(ignored), "{ignored}");
        assert!(!result.analyzed_files.contains(ignored), "{ignored}");
    }
    assert!(!result.analyzed_files.contains("_tools/gen.go"));
    assert!(result.gaps.is_empty());
}

#[test]
fn go_explicit_imports_reach_packages_in_underscore_and_testdata_directories() {
    let main = "main.go";
    let internal = "_internal/x/x.go";
    let fixture = "testdata/fixture/fixture.go";
    let assembly = "_internal/x/x_amd64.s";
    let (files, tracked) = snapshot(&[
        ("go.mod", "module example.com/app\n"),
        (
            main,
            "package main\n\nimport (\n\t\"example.com/app/_internal/x\"\n\t\"example.com/app/testdata/module\"\n)\n",
        ),
        (
            internal,
            "package x\n\nimport \"example.com/app/testdata/fixture\"\n",
        ),
        (assembly, "TEXT ·Value(SB),0,$0-8\n"),
        (fixture, "package fixture\n"),
        (
            "testdata/fixture/_skip.go",
            "package fixture\n\nimport \"example.com/app/testdata/unused\"\n",
        ),
        ("testdata/unused/unused.go", "package unused\n"),
        ("testdata/unused/unused_amd64.s", "TEXT ·Value(SB),0,$0-8\n"),
        ("testdata/module/go.mod", "module example.com/module\n"),
        ("testdata/module/module.go", "package module\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([
            import(main, package("go:_internal/x")),
            import(internal, package("go:testdata/fixture")),
        ])
    );
    assert_eq!(
        result.analyzed_files,
        BTreeSet::from([main, internal, fixture].map(str::to_owned))
    );
    assert!(result.edges.contains(&edge(
        file(assembly),
        package("go:_internal/x"),
        AdapterEdgeKind::PackageMember
    )));
    assert!(
        !result
            .edges
            .iter()
            .any(|edge| edge.source_key == "testdata/unused/unused_amd64.s")
    );
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            main,
            "unresolved Go package import: example.com/app/testdata/module"
        )])
    );
    assert!(is_go_input(internal));
    assert!(!is_go_input("testdata/module/go.mod"));
}
