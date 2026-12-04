use crate::{tests::*, *};
use std::collections::BTreeSet;

#[test]
fn go_version_replacements_skip_versions_raised_by_locally_replaced_dependencies() {
    let dependency = "middle/middle.go";
    let (files, tracked) = snapshot(&[
        (
            "go.mod",
            "module example.com/app\n\nrequire (\n\texample.com/dep v1.0.0\n\texample.com/middle v0.0.0\n)\n\nreplace example.com/dep v1.0.0 => ./fork\n\nreplace example.com/middle => ./middle\n",
        ),
        ("main.go", "package main\n\nimport \"example.com/middle\"\n"),
        (
            "middle/go.mod",
            "module example.com/middle\n\nrequire example.com/dep v1.1.0\n",
        ),
        (dependency, "package middle\n\nimport \"example.com/dep\"\n"),
        ("fork/go.mod", "module example.com/dep\n"),
        ("fork/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result)
            .into_iter()
            .filter(|edge| edge.source_key == dependency)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([import(dependency, external("example.com/dep"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_version_replacements_with_unreplaced_requirements_are_uncertain() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        (
            "go.mod",
            "module example.com/app\n\nrequire (\n\texample.com/dep v1.0.0\n\texample.com/unknown v1.0.0\n)\n\nreplace example.com/dep v1.0.0 => ./fork\n",
        ),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ("fork/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert!(go_imports_of(&result).is_empty());
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            entry,
            "version-constrained Go replace directive for example.com/dep v1.0.0 applies only if that version is selected; requirements outside the repository may select a newer version"
        )])
    );
}

#[test]
fn go_version_replacements_of_self_contained_requirements_apply() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        (
            "go.mod",
            "module example.com/app\n\nrequire example.com/dep v1.0.0\n\nreplace example.com/dep v1.0.0 => ./local\n",
        ),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ("local/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([import(entry, package("go:local"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_version_replacements_with_excluded_requirements_are_uncertain() {
    let dependency = "middle/middle.go";
    let (files, tracked) = snapshot(&[
        (
            "go.mod",
            "module example.com/app\n\nrequire (\n\texample.com/dep v1.0.0\n\texample.com/middle v0.0.0\n)\n\nreplace example.com/dep v1.0.0 => ./dep\n\nreplace example.com/middle => ./middle\n\nexclude example.com/dep v1.1.0\n",
        ),
        ("main.go", "package main\n\nimport \"example.com/middle\"\n"),
        (
            "middle/go.mod",
            "module example.com/middle\n\nrequire example.com/dep v1.1.0\n",
        ),
        (dependency, "package middle\n\nimport \"example.com/dep\"\n"),
        ("dep/go.mod", "module example.com/dep\n"),
        ("dep/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert!(
        go_imports_of(&result)
            .iter()
            .all(|edge| edge.source_key != dependency)
    );
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            dependency,
            "version-constrained Go replace directive for example.com/dep v1.0.0 applies only if that version is selected; main-module exclude directives replace one of its required versions with a version chosen outside the repository"
        )])
    );
}

#[test]
fn go_exclude_blocks_of_unrequired_versions_keep_replacements_certain() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        (
            "go.mod",
            "module example.com/app\n\nrequire example.com/dep v1.0.0\n\nreplace example.com/dep v1.0.0 => ./local\n\nexclude (\n\texample.com/dep v1.2.0\n)\n",
        ),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ("local/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([import(entry, package("go:local"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_version_replacements_above_open_requirements_are_uncertain() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        (
            "go.mod",
            "module example.com/app\n\nrequire (\n\texample.com/dep v1.0.0\n\texample.com/middle v1.0.0\n)\n\nreplace example.com/dep v1.1.0 => ./fork\n",
        ),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ("fork/go.mod", "module example.com/dep\n"),
        ("fork/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert!(go_imports_of(&result).is_empty());
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            entry,
            "version-constrained Go replace directive for example.com/dep v1.1.0 applies only if that version is selected; requirements outside the repository may raise the selected version to it"
        )])
    );
}

#[test]
fn go_version_replacements_above_closed_requirements_are_unused() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        (
            "go.mod",
            "module example.com/app\n\nrequire example.com/dep v1.0.0\n\nreplace example.com/dep v1.0.0 => ./current\n\nreplace example.com/dep v1.1.0 => ./fork\n",
        ),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ("current/go.mod", "module example.com/dep\n"),
        ("current/dep.go", "package dep\n"),
        ("fork/go.mod", "module example.com/dep\n"),
        ("fork/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([import(entry, package("go:current"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_version_replacements_below_open_requirements_stay_external() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        (
            "go.mod",
            "module example.com/app\n\nrequire (\n\texample.com/dep v1.2.0\n\texample.com/middle v1.0.0\n)\n\nreplace example.com/dep v1.1.0 => ./fork\n",
        ),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ("fork/go.mod", "module example.com/dep\n"),
        ("fork/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([import(entry, external("example.com/dep"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_main_module_packages_conflict_only_with_required_replacements() {
    let entry = "main.go";
    for (go_mod, resolved, reported) in [
        (
            "module example.com/app\n\ngo 1.20\n\nreplace example.com/app/sub => ./fork\n",
            Some("go:sub"),
            None,
        ),
        (
            "module example.com/app\n\ngo 1.20\n\nrequire example.com/app/sub v0.0.0\n\nreplace example.com/app/sub => ./fork\n",
            None,
            Some("ambiguous Go package import: example.com/app/sub matches modules in ., fork"),
        ),
    ] {
        let (files, tracked) = snapshot(&[
            ("go.mod", go_mod),
            (entry, "package main\n\nimport \"example.com/app/sub\"\n"),
            ("sub/sub.go", "package sub\n"),
            ("fork/go.mod", "module example.com/app/sub\n\ngo 1.20\n"),
            ("fork/sub.go", "package sub\n"),
        ]);

        let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

        assert_eq!(
            go_imports_of(&result)
                .into_iter()
                .filter(|edge| edge.source_key == entry)
                .collect::<BTreeSet<_>>(),
            resolved
                .map(|key| import(entry, package(key)))
                .into_iter()
                .collect::<BTreeSet<_>>(),
            "{go_mod}"
        );
        assert_eq!(
            result.gaps,
            reported
                .map(|message| gap(entry, message))
                .into_iter()
                .collect::<BTreeSet<_>>(),
            "{go_mod}"
        );
    }
}

#[test]
fn go_replacement_imports_check_every_replaced_prefix_for_the_package() {
    let entry = "c/main.go";
    let cases = [
        (&["a/sub/pkg/pkg.go"][..], Some("go:a/sub/pkg"), None),
        (
            &["a/sub/pkg/pkg.go", "b/pkg/pkg.go"][..],
            None,
            Some("ambiguous Go package import: example.com/app/sub/pkg matches modules in a, b"),
        ),
        (
            &[][..],
            None,
            Some("unresolved Go package import: example.com/app/sub/pkg"),
        ),
    ];
    for (packages, resolved, reported) in cases {
        let mut sources = vec![
            (
                "c/go.mod",
                "module example.com/tool\n\ngo 1.22\n\nrequire (\n\texample.com/app v0.0.0\n\texample.com/app/sub v0.0.0\n)\n\nreplace example.com/app => ../a\n\nreplace example.com/app/sub => ../b\n",
            ),
            ("a/go.mod", "module example.com/app\n\ngo 1.22\n"),
            ("b/go.mod", "module example.com/app/sub\n\ngo 1.22\n"),
            ("b/b.go", "package sub\n"),
            (
                entry,
                "package main\n\nimport \"example.com/app/sub/pkg\"\n",
            ),
        ];
        sources.extend(packages.iter().map(|path| (*path, "package pkg\n")));
        let (files, tracked) = snapshot(&sources);

        let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

        assert_eq!(
            go_imports_of(&result)
                .into_iter()
                .filter(|edge| edge.source_key == entry)
                .collect::<BTreeSet<_>>(),
            resolved
                .map(|key| import(entry, package(key)))
                .into_iter()
                .collect::<BTreeSet<_>>(),
            "{packages:?}"
        );
        assert_eq!(
            result.gaps,
            reported
                .map(|message| gap(entry, message))
                .into_iter()
                .collect::<BTreeSet<_>>(),
            "{packages:?}"
        );
    }
}

#[test]
fn go_main_module_packages_resolve_past_longer_replacements_that_lack_them() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        (
            "go.mod",
            "module example.com/app\n\ngo 1.22\n\nrequire example.com/app/sub v0.0.0\n\nreplace example.com/app/sub => ./b\n",
        ),
        (
            entry,
            "package main\n\nimport \"example.com/app/sub/pkg\"\n",
        ),
        ("sub/pkg/pkg.go", "package pkg\n"),
        ("b/go.mod", "module example.com/app/sub\n\ngo 1.22\n"),
        ("b/b.go", "package sub\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result)
            .into_iter()
            .filter(|edge| edge.source_key == entry)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([import(entry, package("go:sub/pkg"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_work_replacements_discard_the_requirements_of_overridden_module_replacements() {
    let entry = "app/main.go";
    let (files, tracked) = snapshot(&[
        ("go.work", "use ./app\n\nreplace example.com/dep => ./new\n"),
        (
            "app/go.mod",
            "module example.com/app\n\nrequire (\n\texample.com/dep v1.0.0\n\texample.com/other v1.0.0\n)\n\nreplace example.com/dep => ../old\n\nreplace example.com/other v1.0.0 => ../v1\n\nreplace example.com/other v1.1.0 => ../v2\n",
        ),
        (entry, "package main\n\nimport \"example.com/other\"\n"),
        (
            "new/go.mod",
            "module example.com/dep\n\nrequire example.com/other v1.0.0\n",
        ),
        ("new/dep.go", "package dep\n"),
        (
            "old/go.mod",
            "module example.com/dep\n\nrequire example.com/other v1.1.0\n",
        ),
        ("old/dep.go", "package dep\n"),
        ("v1/go.mod", "module example.com/other\n"),
        ("v1/other.go", "package other\n"),
        ("v2/go.mod", "module example.com/other\n"),
        ("v2/other.go", "package other\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([import(entry, package("go:v1"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_work_remote_replacements_discard_the_requirements_of_overridden_local_replacements() {
    let entry = "app/main.go";
    let (files, tracked) = snapshot(&[
        (
            "go.work",
            "use ./app\n\nreplace example.com/dep => example.com/upstream v1.0.0\n",
        ),
        (
            "app/go.mod",
            "module example.com/app\n\nrequire (\n\texample.com/dep v1.0.0\n\texample.com/other v1.0.0\n)\n\nreplace example.com/dep => ../old\n\nreplace example.com/other v1.0.0 => ../v1\n",
        ),
        (entry, "package main\n\nimport \"example.com/other\"\n"),
        (
            "old/go.mod",
            "module example.com/dep\n\nrequire example.com/other v1.1.0\n",
        ),
        ("old/dep.go", "package dep\n"),
        ("v1/go.mod", "module example.com/other\n"),
        ("v1/other.go", "package other\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert!(go_imports_of(&result).is_empty());
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            entry,
            "version-constrained Go replace directive for example.com/other v1.0.0 applies only if that version is selected; requirements outside the repository may select a newer version"
        )])
    );
}

fn exact_and_fallback_replacements_of_dep(
    go_work: Option<&str>,
    go_mod: &str,
) -> BTreeSet<AdapterEdge> {
    let entry = "main.go";
    let mut files = vec![
        ("go.mod", go_mod),
        (entry, "package main\n\nimport \"example.com/other\"\n"),
        (
            "new/go.mod",
            "module example.com/dep\n\nrequire example.com/other v1.0.0\n",
        ),
        ("new/dep.go", "package dep\n"),
        (
            "old/go.mod",
            "module example.com/dep\n\nrequire example.com/other v1.1.0\n",
        ),
        ("old/dep.go", "package dep\n"),
        ("v1/go.mod", "module example.com/other\n"),
        ("v1/other.go", "package other\n"),
        ("v2/go.mod", "module example.com/other\n"),
        ("v2/other.go", "package other\n"),
    ];
    files.extend(go_work.map(|go_work| ("go.work", go_work)));
    let (files, tracked) = snapshot(&files);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
    go_imports_of(&result)
}

#[test]
fn go_exact_version_replacements_take_precedence_over_fallbacks_in_go_mod() {
    let edges = exact_and_fallback_replacements_of_dep(
        None,
        "module example.com/app\n\nrequire (\n\texample.com/dep v1.0.0\n\texample.com/other v1.0.0\n)\n\nreplace example.com/dep => ./old\n\nreplace example.com/dep v1.0.0 => ./new\n\nreplace example.com/other v1.0.0 => ./v1\n\nreplace example.com/other v1.1.0 => ./v2\n",
    );

    assert_eq!(edges, BTreeSet::from([import("main.go", package("go:v1"))]));
}

#[test]
fn go_exact_version_replacements_take_precedence_over_fallbacks_in_go_work() {
    let edges = exact_and_fallback_replacements_of_dep(
        Some(
            "use .\n\nreplace example.com/dep => ./old\n\nreplace example.com/dep v1.0.0 => ./new\n\nreplace example.com/other v1.0.0 => ./v1\n\nreplace example.com/other v1.1.0 => ./v2\n",
        ),
        "module example.com/app\n\nrequire (\n\texample.com/dep v1.0.0\n\texample.com/other v1.0.0\n)\n",
    );

    assert_eq!(edges, BTreeSet::from([import("main.go", package("go:v1"))]));
}

#[test]
fn go_work_replacements_of_other_versions_leave_module_fallbacks_in_effect() {
    let entry = "app/main.go";
    let (files, tracked) = snapshot(&[
        (
            "go.work",
            "use ./app\n\nreplace example.com/dep v1.0.0 => ./work_v1\n",
        ),
        (
            "app/go.mod",
            "module example.com/app\n\nrequire (\n\texample.com/dep v1.1.0\n\texample.com/other v1.0.0\n)\n\nreplace example.com/dep => ../mod_fallback\n\nreplace example.com/other v1.0.0 => ../v1\n\nreplace example.com/other v1.1.0 => ../v2\n",
        ),
        (
            entry,
            "package main\n\nimport (\n\t\"example.com/dep\"\n\t\"example.com/other\"\n)\n",
        ),
        (
            "work_v1/go.mod",
            "module example.com/dep\n\nrequire example.com/other v1.1.0\n",
        ),
        ("work_v1/dep.go", "package dep\n"),
        (
            "mod_fallback/go.mod",
            "module example.com/dep\n\nrequire example.com/other v1.0.0\n",
        ),
        ("mod_fallback/dep.go", "package dep\n"),
        ("v1/go.mod", "module example.com/other\n"),
        ("v1/other.go", "package other\n"),
        ("v2/go.mod", "module example.com/other\n"),
        ("v2/other.go", "package other\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([
            import(entry, package("go:mod_fallback")),
            import(entry, package("go:v1")),
        ])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_exact_version_replacements_with_fallbacks_stay_uncertain_in_open_graphs() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        (
            "go.mod",
            "module example.com/app\n\nrequire (\n\texample.com/dep v1.0.0\n\texample.com/unknown v1.0.0\n)\n\nreplace example.com/dep => ./old\n\nreplace example.com/dep v1.0.0 => ./new\n",
        ),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ("old/dep.go", "package dep\n"),
        ("new/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert!(go_imports_of(&result).is_empty());
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            entry,
            "version-constrained Go replace directive for example.com/dep v1.0.0 applies only if that version is selected; requirements outside the repository may select a newer version"
        )])
    );
}
