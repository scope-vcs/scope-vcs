use crate::{tests::*, *};
use std::collections::BTreeSet;

const GO_MOD: &str = "module example.com/app\n\ngo 1.20\n\nrequire (\n\texample.com/dep v1.0.0\n\texample.com/b v1.0.0\n)\n";
const MANIFEST: &str = "# example.com/dep v1.0.0\n## explicit\nexample.com/dep\n# example.com/b v1.0.0\n## explicit\nexample.com/b\n";
const WORKSPACE_MANIFEST: &str = "\u{feff}## workspace\n# example.com/dep v1.0.0\n## explicit\nexample.com/dep\n# example.com/b v1.0.0\n## explicit\nexample.com/b\n";
const WORKSPACE_REPLACED_MANIFEST: &str = "\u{feff}## workspace\n# example.com/dep v1.0.0 => ./app/fork\n## explicit\nexample.com/dep\n# example.com/dep => ./app/fork\n";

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

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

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
fn go_vendor_trees_without_a_manifest_cannot_satisfy_requirements() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        ("go.mod", GO_MOD),
        (
            entry,
            "package main\n\nimport (\n\t\"fmt\"\n\t\"example.com/dep\"\n)\n",
        ),
        ("vendor/example.com/dep/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        entry_imports(&result, entry),
        BTreeSet::from([import(entry, external("fmt"))])
    );
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            entry,
            "Go package import example.com/dep cannot build because the vendor directory in . has no vendor/modules.txt for the requirements or replacements in go.mod",
        )])
    );
}

#[test]
fn go_standalone_vendor_trees_without_a_manifest_resolve_unrequired_imports() {
    let entry = "main.go";
    let vendored = "vendor/example.com/dep/dep.go";
    let (files, tracked) = snapshot(&[
        ("go.mod", "module example.com/app\n\ngo 1.20\n"),
        (
            entry,
            "package main\n\nimport (\n\t\"fmt\"\n\t\"example.com/dep\"\n)\n",
        ),
        (vendored, "package dep\n"),
        ("vendor/fmt/fmt.go", "package fmt\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        entry_imports(&result, entry),
        BTreeSet::from([
            import(entry, external("fmt")),
            import(entry, package("go:vendor/example.com/dep")),
        ])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_vendor_trees_without_a_manifest_stay_inactive_before_go_1_14_and_in_workspaces() {
    let entry = "app/main.go";
    for (go_mod, go_work) in [
        ("module example.com/app\n\ngo 1.13\n", None),
        ("module example.com/app\n", None),
        (
            "module example.com/app\n\ngo 1.20\n",
            Some("go 1.22\n\nuse ./app\n"),
        ),
    ] {
        let mut entries = vec![
            ("app/go.mod", go_mod),
            ("app/vendor/example.com/dep/dep.go", "package dep\n"),
            (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ];
        entries.extend(go_work.map(|go_work| ("go.work", go_work)));
        let (files, tracked) = snapshot(&entries);

        let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

        assert_eq!(
            entry_imports(&result, entry),
            BTreeSet::from([import(entry, external("example.com/dep"))]),
            "{go_mod} {go_work:?}"
        );
        assert!(result.gaps.is_empty(), "{go_mod}: {:?}", result.gaps);
    }
}

#[test]
fn go_workspace_vendor_trees_replace_module_vendor_trees() {
    let entry = "app/main.go";
    let (files, tracked) = snapshot(&[
        ("go.work", "go 1.22\n\nuse ./app\n"),
        ("vendor/modules.txt", WORKSPACE_MANIFEST),
        ("vendor/example.com/dep/dep.go", "package dep\n"),
        ("app/go.mod", GO_MOD),
        ("app/vendor/modules.txt", MANIFEST),
        ("app/vendor/example.com/dep/dep.go", "package dep\n"),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result)
            .into_iter()
            .filter(|edge| edge.source_key == entry)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([import(entry, package("go:vendor/example.com/dep"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

const REPLACED_GO_MOD: &str = "module example.com/app\n\ngo 1.20\n\nrequire example.com/dep v1.0.0\n\nreplace example.com/dep => ./fork\n";
const REPLACED_MANIFEST: &str = "# example.com/dep v1.0.0 => ./fork\n## explicit\nexample.com/dep\n# example.com/dep => ./fork\n";

#[test]
fn go_vendor_trees_take_precedence_over_local_replacements() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        ("go.mod", REPLACED_GO_MOD),
        ("fork/go.mod", "module example.com/dep\n\ngo 1.20\n"),
        ("fork/dep.go", "package dep\n"),
        ("vendor/modules.txt", REPLACED_MANIFEST),
        ("vendor/example.com/dep/dep.go", "package dep\n"),
        ("internal/internal.go", "package internal\n"),
        (
            entry,
            "package main\n\nimport (\n\t\"example.com/app/internal\"\n\t\"example.com/dep\"\n)\n",
        ),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result)
            .into_iter()
            .filter(|edge| edge.source_key == entry)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            import(entry, package("go:internal")),
            import(entry, package("go:vendor/example.com/dep")),
        ])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_workspace_vendor_trees_take_precedence_over_local_replacements() {
    let entry = "app/main.go";
    let uses = "go 1.22\n\nuse (\n\t./app\n\t./lib\n)\n";
    let overriding = format!("{uses}\nreplace example.com/dep => ./app/fork\n");
    let version_replaced = "module example.com/app\n\ngo 1.20\n\nrequire example.com/dep v1.0.0\n\nreplace example.com/dep v1.0.0 => ./other\n";
    for (go_work, go_mod) in [
        (uses, REPLACED_GO_MOD),
        (overriding.as_str(), version_replaced),
    ] {
        let (files, tracked) = snapshot(&[
            ("go.work", go_work),
            ("vendor/modules.txt", WORKSPACE_REPLACED_MANIFEST),
            ("vendor/example.com/dep/dep.go", "package dep\n"),
            ("app/go.mod", go_mod),
            ("app/fork/go.mod", "module example.com/dep\n\ngo 1.20\n"),
            ("app/fork/dep.go", "package dep\n"),
            ("lib/go.mod", "module example.com/lib\n\ngo 1.20\n"),
            ("lib/lib.go", "package lib\n"),
            (
                entry,
                "package main\n\nimport (\n\t\"example.com/dep\"\n\t\"example.com/lib\"\n)\n",
            ),
        ]);

        let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

        assert_eq!(
            entry_imports(&result, entry),
            BTreeSet::from([
                import(entry, package("go:lib")),
                import(entry, package("go:vendor/example.com/dep")),
            ]),
            "{go_work}"
        );
        assert!(result.gaps.is_empty(), "{go_work}: {:?}", result.gaps);
    }
}

#[test]
fn go_vendor_trees_stay_inactive_for_modules_before_go_1_14() {
    let entry = "main.go";
    for go_mod in [
        "module example.com/app\n\ngo 1.13\n\nrequire example.com/dep v1.0.0\n\nreplace example.com/dep => ./fork\n",
        "module example.com/app\n\nrequire example.com/dep v1.0.0\n\nreplace example.com/dep => ./fork\n",
    ] {
        let (files, tracked) = snapshot(&[
            ("go.mod", go_mod),
            ("fork/go.mod", "module example.com/dep\n\ngo 1.13\n"),
            ("fork/dep.go", "package dep\n"),
            ("vendor/modules.txt", REPLACED_MANIFEST),
            ("vendor/example.com/dep/dep.go", "package dep\n"),
            (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ]);

        let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

        assert_eq!(
            go_imports_of(&result)
                .into_iter()
                .filter(|edge| edge.source_key == entry)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([import(entry, package("go:fork"))]),
            "{go_mod}"
        );
        assert!(result.gaps.is_empty(), "{go_mod}: {:?}", result.gaps);
    }
}

fn entry_imports(result: &AdapterResult, entry: &str) -> BTreeSet<AdapterEdge> {
    go_imports_of(result)
        .into_iter()
        .filter(|edge| edge.source_key == entry)
        .collect()
}

#[test]
fn go_workspaces_ignore_vendor_trees_generated_for_standalone_module_builds() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        ("go.work", "go 1.22\n\nuse .\n"),
        ("go.mod", REPLACED_GO_MOD),
        ("fork/go.mod", "module example.com/dep\n\ngo 1.20\n"),
        ("fork/dep.go", "package dep\n"),
        ("vendor/modules.txt", REPLACED_MANIFEST),
        ("vendor/example.com/dep/dep.go", "package dep\n"),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        entry_imports(&result, entry),
        BTreeSet::from([import(entry, package("go:fork"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_modules_ignore_vendor_trees_generated_for_workspace_builds() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        ("go.mod", REPLACED_GO_MOD),
        ("fork/go.mod", "module example.com/dep\n\ngo 1.20\n"),
        ("fork/dep.go", "package dep\n"),
        ("vendor/modules.txt", WORKSPACE_MANIFEST),
        ("vendor/example.com/dep/dep.go", "package dep\n"),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        entry_imports(&result, entry),
        BTreeSet::from([import(entry, package("go:fork"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_vendor_manifests_without_content_are_gaps() {
    let entry = "main.go";
    for go_work in [None, Some("go 1.22\n\nuse .\n")] {
        let (mut files, mut tracked) = snapshot(&[
            ("go.mod", REPLACED_GO_MOD),
            ("fork/go.mod", "module example.com/dep\n\ngo 1.20\n"),
            ("fork/dep.go", "package dep\n"),
            ("vendor/example.com/dep/dep.go", "package dep\n"),
            (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ]);
        files.push(unmaterialized("vendor/modules.txt"));
        tracked.insert("vendor/modules.txt".to_owned());
        if let Some(go_work) = go_work {
            files.push(AdapterInputFile {
                path: "go.work".into(),
                content: Some(go_work.into()),
            });
            tracked.insert("go.work".to_owned());
        }

        let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

        assert!(entry_imports(&result, entry).is_empty(), "{go_work:?}");
        assert_eq!(
            result.gaps,
            BTreeSet::from([gap(
                entry,
                "Go package import example.com/dep may resolve through vendor/modules.txt in ., which is not materialized",
            )]),
            "{go_work:?}"
        );
    }
}

#[test]
fn go_1_23_vendor_trees_import_only_packages_listed_in_modules_txt() {
    let entry = "main.go";
    let unlisted = "Go package import example.com/dep cannot build because vendor/modules.txt in . does not list it, and Go 1.23 and later ignore unlisted vendored packages";
    for (go_mod, manifest, gap_message) in [
        ("module example.com/app\n\ngo 1.23\n", None, Some(unlisted)),
        (
            "module example.com/app\n\ngo 1.23\n\nrequire example.com/dep v1.0.0\n",
            Some("# example.com/dep v1.0.0\n## explicit\nexample.com/dep\n"),
            None,
        ),
        (
            "module example.com/app\n\ngo 1.23\n\nrequire example.com/other v1.0.0\n",
            Some("# example.com/other v1.0.0\n## explicit\nexample.com/other\n"),
            Some(unlisted),
        ),
        ("module example.com/app\n\ngo 1.20\n", None, None),
    ] {
        let mut entries = vec![
            ("go.mod", go_mod),
            ("vendor/example.com/dep/dep.go", "package dep\n"),
            (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ];
        entries.extend(manifest.map(|manifest| ("vendor/modules.txt", manifest)));
        let (files, tracked) = snapshot(&entries);

        let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

        match gap_message {
            Some(message) => {
                assert!(entry_imports(&result, entry).is_empty(), "{go_mod}");
                assert_eq!(
                    result.gaps,
                    BTreeSet::from([gap(entry, message)]),
                    "{go_mod}"
                );
            }
            None => {
                assert_eq!(
                    entry_imports(&result, entry),
                    BTreeSet::from([import(entry, package("go:vendor/example.com/dep"))]),
                    "{go_mod}"
                );
                assert!(result.gaps.is_empty(), "{go_mod}: {:?}", result.gaps);
            }
        }
    }
}

#[test]
fn go_vendor_mode_rejects_replaced_packages_absent_from_the_vendor_tree() {
    let module = [
        ("go.mod", REPLACED_GO_MOD),
        ("fork/go.mod", "module example.com/dep\n\ngo 1.20\n"),
        ("fork/dep.go", "package dep\n"),
        ("vendor/modules.txt", REPLACED_MANIFEST),
        ("main.go", "package main\n\nimport \"example.com/dep\"\n"),
    ];
    let workspace = [
        ("go.work", "go 1.22\n\nuse (\n\t./app\n\t./lib\n)\n"),
        ("vendor/modules.txt", WORKSPACE_REPLACED_MANIFEST),
        ("app/go.mod", REPLACED_GO_MOD),
        ("app/fork/go.mod", "module example.com/dep\n\ngo 1.20\n"),
        ("app/fork/dep.go", "package dep\n"),
        ("lib/go.mod", "module example.com/lib\n\ngo 1.20\n"),
        ("lib/lib.go", "package lib\n"),
        (
            "app/main.go",
            "package main\n\nimport (\n\t\"example.com/dep\"\n\t\"example.com/lib\"\n)\n",
        ),
    ];
    for (sources, entry, resolved) in [
        (&module[..], "main.go", BTreeSet::new()),
        (
            &workspace[..],
            "app/main.go",
            BTreeSet::from([import("app/main.go", package("go:lib"))]),
        ),
    ] {
        let (files, tracked) = snapshot(sources);

        let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

        assert_eq!(entry_imports(&result, entry), resolved);
        assert_eq!(
            result.gaps,
            BTreeSet::from([gap(entry, "unresolved Go package import: example.com/dep")])
        );
    }
}

#[test]
fn go_vendor_manifests_inconsistent_with_go_mod_are_gaps() {
    let entry = "main.go";
    let inconsistent = "Go package import example.com/dep cannot build because vendor/modules.txt in . is inconsistent with the module requirements or replacements";
    for (go_mod, manifest) in [
        (
            "module example.com/app\n\ngo 1.23\n\nrequire example.com/dep v1.1.0\n",
            "# example.com/dep v1.0.0\n## explicit\nexample.com/dep\n",
        ),
        (
            "module example.com/app\n\ngo 1.23\n\nrequire example.com/dep v1.0.0\n",
            "# example.com/dep v1.0.0\nexample.com/dep\n",
        ),
        (
            "module example.com/app\n\ngo 1.23\n\nrequire example.com/dep v1.0.0\n\nreplace example.com/dep => ./other\n",
            "# example.com/dep v1.0.0 => ./fork\n## explicit\nexample.com/dep\n# example.com/dep => ./fork\n",
        ),
    ] {
        let (files, tracked) = snapshot(&[
            ("go.mod", go_mod),
            ("vendor/modules.txt", manifest),
            ("vendor/example.com/dep/dep.go", "package dep\n"),
            (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ]);

        let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

        assert!(entry_imports(&result, entry).is_empty(), "{go_mod}");
        assert_eq!(
            result.gaps,
            BTreeSet::from([gap(entry, inconsistent)]),
            "{go_mod}"
        );
    }
}
