use crate::{tests::*, *};
use std::collections::BTreeSet;

const GO_MOD: &str = "module example.com/app\n\ngo 1.20\n\nrequire (\n\texample.com/dep v1.0.0\n\texample.com/b v1.0.0\n)\n";
const MANIFEST: &str = "# example.com/dep v1.0.0\n## explicit\nexample.com/dep\n# example.com/b v1.0.0\n## explicit\nexample.com/b\n";

#[test]
fn go_imports_of_vendored_modules_resolve_to_the_vendor_tree() {
    let entry = "main.go";
    let vendored = "vendor/example.com/dep/dep.go";
    let (files, tracked) = snapshot(&[
        ("go.mod", GO_MOD),
        ("vendor/modules.txt", MANIFEST),
        (
            entry,
            "package main\n\nimport (\n\t\"fmt\"\n\t\"example.com/dep\"\n)\n",
        ),
        (vendored, "package dep\n\nimport \"example.com/b\"\n"),
        ("vendor/example.com/b/b.go", "package b\n"),
    ]);

    let result = analyze_go(&files, &tracked);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([
            import(entry, external("fmt")),
            import(entry, package("go:vendor/example.com/dep")),
            import(vendored, package("go:vendor/example.com/b")),
        ])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_vendor_trees_without_a_manifest_stay_inactive() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        ("go.mod", GO_MOD),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ("vendor/example.com/dep/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([import(entry, external("example.com/dep"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_workspace_vendor_trees_replace_module_vendor_trees() {
    let entry = "app/main.go";
    let (files, tracked) = snapshot(&[
        ("go.work", "go 1.22\n\nuse ./app\n"),
        ("vendor/modules.txt", MANIFEST),
        ("vendor/example.com/dep/dep.go", "package dep\n"),
        ("app/go.mod", GO_MOD),
        ("app/vendor/modules.txt", MANIFEST),
        ("app/vendor/example.com/dep/dep.go", "package dep\n"),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
    ]);

    let result = analyze_go(&files, &tracked);

    assert_eq!(
        go_imports_of(&result)
            .into_iter()
            .filter(|edge| edge.source_key == entry)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([import(entry, package("go:vendor/example.com/dep"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}
