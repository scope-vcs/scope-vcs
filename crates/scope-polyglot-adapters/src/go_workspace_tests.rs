use crate::{tests::*, *};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

#[test]
fn go_module_replacements_govern_imports_from_every_workspace_module() {
    let entry = "a/main.go";
    let (files, tracked) = snapshot(&[
        ("go.work", "use (\n\t./a\n\t./b\n)\n"),
        ("a/go.mod", "module example.com/a\n"),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
        (
            "b/go.mod",
            "module example.com/b\n\nreplace example.com/dep => ../fork\n",
        ),
        ("b/b.go", "package b\n"),
        ("fork/go.mod", "module example.com/fork\n"),
        ("fork/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([import(entry, package("go:fork"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_workspace_modules_agreeing_on_a_replacement_resolve_to_it() {
    let entry = "a/main.go";
    let (files, tracked) = snapshot(&[
        ("go.work", "use ./a\nuse ./b\n"),
        (
            "a/go.mod",
            "module example.com/a\nreplace example.com/dep => ../fork\n",
        ),
        (entry, "package main\n\nimport \"example.com/dep/sub\"\n"),
        (
            "b/go.mod",
            "module example.com/b\nreplace example.com/dep => ../fork/\n",
        ),
        ("fork/sub/sub.go", "package sub\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([import(entry, package("go:fork/sub"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_conflicting_workspace_module_replacements_need_a_go_work_override() {
    let cases = [
        ("", None),
        ("replace example.com/dep => ./fork1\n", Some("go:fork1")),
    ];
    for (directives, target) in cases {
        let entry = "a/main.go";
        let go_work = format!("use (\n\t./a\n\t./b\n)\n{directives}");
        let (files, tracked) = snapshot(&[
            ("go.work", &go_work),
            (
                "a/go.mod",
                "module example.com/a\nreplace example.com/dep => ../fork1\n",
            ),
            (entry, "package main\n\nimport \"example.com/dep\"\n"),
            (
                "b/go.mod",
                "module example.com/b\nreplace example.com/dep => ../fork2\n",
            ),
            ("fork1/dep.go", "package dep\n"),
            ("fork2/dep.go", "package dep\n"),
        ]);

        let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

        let expected = target.map(|key| import(entry, package(key)));
        assert_eq!(
            go_imports_of(&result),
            expected.into_iter().collect(),
            "{directives}"
        );
        let gaps = match target {
            Some(_) => BTreeSet::new(),
            None => BTreeSet::from([gap(
                entry,
                "conflicting Go replace directives for example.com/dep in workspace modules: fork1, fork2; add a go.work replace to choose one",
            )]),
        };
        assert_eq!(result.gaps, gaps, "{directives}");
    }
}

#[test]
fn go_workspace_module_version_replacements_follow_the_selected_version() {
    let cases = [("v1.0.0", "go:fork1"), ("v2.0.0", "go:fork2")];
    for (selected, target) in cases {
        let entry = "a/main.go";
        let a_mod = format!(
            "module example.com/a\nrequire example.com/dep {selected}\nreplace example.com/dep v1.0.0 => ../fork1\n"
        );
        let (files, tracked) = snapshot(&[
            ("go.work", "use ./a\nuse ./b\n"),
            ("a/go.mod", &a_mod),
            (entry, "package main\n\nimport \"example.com/dep\"\n"),
            (
                "b/go.mod",
                "module example.com/b\nreplace example.com/dep => ../fork2\n",
            ),
            ("fork1/dep.go", "package dep\n"),
            ("fork2/dep.go", "package dep\n"),
        ]);

        let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

        assert_eq!(
            go_imports_of(&result),
            BTreeSet::from([import(entry, package(target))]),
            "{selected}"
        );
        assert!(result.gaps.is_empty(), "{selected}: {:?}", result.gaps);
    }
}

#[test]
fn go_workspace_members_outside_the_workspace_directory_use_its_replacements() {
    let entry = "a/main.go";
    let (files, tracked) = snapshot(&[
        (
            "workspace/go.work",
            "use ../a\n\nreplace example.com/dep => ../fork\n",
        ),
        (
            "a/go.mod",
            "module example.com/a\n\nrequire example.com/dep v1.0.0\n",
        ),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ("fork/go.mod", "module example.com/fork\n"),
        ("fork/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([import(entry, package("go:fork"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_sibling_workspaces_disagreeing_on_a_member_import_are_ambiguous() {
    let entry = "a/main.go";
    let (files, tracked) = snapshot(&[
        (
            "one/go.work",
            "use ../a\n\nreplace example.com/dep => ../fork1\n",
        ),
        (
            "two/go.work",
            "use ../a\n\nreplace example.com/dep => ../fork2\n",
        ),
        ("a/go.mod", "module example.com/a\n"),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ("fork1/dep.go", "package dep\n"),
        ("fork2/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert!(go_imports_of(&result).is_empty());
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            entry,
            "ambiguous Go package import: example.com/dep resolves differently in go.work workspaces one, two"
        )])
    );
}

#[test]
fn go_work_remote_replacements_override_module_local_replacements() {
    let entry = "a/main.go";
    let (files, tracked) = snapshot(&[
        (
            "go.work",
            "use ./a\n\nreplace example.com/dep => example.com/upstream v1.0.0\n",
        ),
        (
            "a/go.mod",
            "module example.com/a\n\nreplace example.com/dep => ../fork\n",
        ),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ("fork/go.mod", "module example.com/fork\n"),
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
fn go_module_remote_replacements_shadow_repository_modules_with_the_replaced_path() {
    let entry = "a/main.go";
    let (files, tracked) = snapshot(&[
        (
            "a/go.mod",
            "module example.com/a\n\nreplace example.com/dep => example.com/upstream v1.0.0\n",
        ),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ("dep/go.mod", "module example.com/dep\n"),
        ("dep/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([import(entry, external("example.com/dep"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_workspace_modules_disagreeing_on_local_and_remote_replacements_conflict() {
    let entry = "a/main.go";
    let (files, tracked) = snapshot(&[
        ("go.work", "use (\n\t./a\n\t./b\n)\n"),
        (
            "a/go.mod",
            "module example.com/a\nreplace example.com/dep => ../fork\n",
        ),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
        (
            "b/go.mod",
            "module example.com/b\nreplace example.com/dep => example.com/upstream v1.0.0\n",
        ),
        ("fork/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert!(go_imports_of(&result).is_empty());
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            entry,
            "conflicting Go replace directives for example.com/dep in workspace modules: fork, example.com/upstream v1.0.0; add a go.work replace to choose one",
        )])
    );
}

#[test]
fn go_package_lookups_stop_at_nested_module_boundaries() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        (
            "go.mod",
            "module example.com/app\n\ngo 1.20\n\nrequire example.com/dep v1.0.0\n\nreplace example.com/dep => ./fork\n",
        ),
        ("lib/go.mod", "module example.com/other\n\ngo 1.20\n"),
        ("lib/lib.go", "package lib\n"),
        ("fork/go.mod", "module example.com/dep\n\ngo 1.20\n"),
        ("fork/dep.go", "package dep\n"),
        ("fork/sub/go.mod", "module example.com/sub\n\ngo 1.20\n"),
        ("fork/sub/sub.go", "package sub\n"),
        (
            entry,
            "package main\n\nimport (\n\t\"example.com/app/lib\"\n\t\"example.com/dep\"\n\t\"example.com/dep/sub\"\n)\n",
        ),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result)
            .into_iter()
            .filter(|edge| edge.source_key == entry)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([import(entry, package("go:fork"))])
    );
    assert_eq!(
        result.gaps,
        BTreeSet::from([
            gap(entry, "unresolved Go package import: example.com/app/lib"),
            gap(entry, "unresolved Go package import: example.com/dep/sub"),
        ])
    );
}

#[test]
fn go_quoted_manifest_paths_keep_their_spaces() {
    let cases = [
        (
            "main.go",
            vec![
                (
                    "go.mod",
                    "module example.com/app\nreplace example.com/dep => \"./local fork\" // fork\n",
                ),
                ("main.go", "package main\n\nimport \"example.com/dep\"\n"),
            ],
        ),
        (
            "my app/main.go",
            vec![
                (
                    "go.work",
                    "use \"./my app\"\nreplace example.com/dep => `./local fork`\n",
                ),
                ("my app/go.mod", "module example.com/app\n"),
                (
                    "my app/main.go",
                    "package main\n\nimport \"example.com/dep\"\n",
                ),
            ],
        ),
    ];
    for (entry, mut sources) in cases {
        sources.extend([
            ("local/dep.go", "package dep\n"),
            ("local fork/dep.go", "package dep\n"),
        ]);
        let (files, tracked) = snapshot(&sources);

        let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

        assert_eq!(
            go_imports_of(&result),
            BTreeSet::from([import(entry, package("go:local fork"))]),
            "{entry}"
        );
        assert!(result.gaps.is_empty(), "{entry}: {:?}", result.gaps);
    }
}

#[test]
fn go_required_dependencies_ignore_unselected_repository_modules_with_their_path() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        (
            "go.mod",
            "module example.com/app\n\nrequire example.com/dep v1.0.0\n",
        ),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ("localdep/go.mod", "module example.com/dep\n"),
        ("localdep/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([import(entry, external("example.com/dep"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_locally_replaced_dependencies_resolve_with_the_main_module_replacements() {
    let dependency = "fork/dep.go";
    let (files, tracked) = snapshot(&[
        (
            "go.mod",
            "module example.com/app\n\nrequire example.com/dep v1.0.0\n\nreplace example.com/dep => ./fork\n\nreplace example.com/transitive => ./right\n",
        ),
        ("main.go", "package main\n\nimport \"example.com/dep\"\n"),
        (
            "fork/go.mod",
            "module example.com/dep\n\nreplace example.com/transitive => ../wrong\n",
        ),
        (
            dependency,
            "package dep\n\nimport \"example.com/transitive\"\n",
        ),
        ("right/t.go", "package transitive\n"),
        ("wrong/t.go", "package transitive\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result)
            .into_iter()
            .filter(|edge| edge.source_key == dependency)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([import(dependency, package("go:right"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_unrequired_replacements_leave_the_replaced_module_in_its_own_build() {
    let library = "lib/lib.go";
    let (files, tracked) = snapshot(&[
        (
            "app/go.mod",
            "module example.com/app\n\nreplace example.com/lib => ../lib\n",
        ),
        ("app/main.go", "package main\n"),
        (
            "lib/go.mod",
            "module example.com/lib\n\nrequire example.com/dep v1.0.0\n\nreplace example.com/dep => ../dep\n",
        ),
        (library, "package lib\n\nimport \"example.com/dep\"\n"),
        ("dep/go.mod", "module example.com/dep\n"),
        ("dep/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([import(library, package("go:dep"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_replacements_of_the_standalone_main_module_are_ignored() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        (
            "go.mod",
            "module example.com/app\n\nreplace example.com/app => ./fork\n",
        ),
        (entry, "package main\n\nimport \"example.com/app/dep\"\n"),
        ("dep/dep.go", "package dep\n"),
        ("fork/go.mod", "module example.com/app\n"),
        ("fork/dep/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([import(entry, package("go:dep"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_dependencies_shared_by_builds_that_disagree_on_an_import_are_ambiguous() {
    let dependency = "fork/dep.go";
    let (files, tracked) = snapshot(&[
        (
            "app1/go.mod",
            "module example.com/app1\n\nrequire example.com/dep v1.0.0\n\nreplace example.com/dep => ../fork\n\nreplace example.com/transitive => ../right1\n",
        ),
        (
            "app1/main.go",
            "package main\n\nimport \"example.com/dep\"\n",
        ),
        (
            "app2/go.mod",
            "module example.com/app2\n\nrequire example.com/dep v1.0.0\n\nreplace example.com/dep => ../fork\n\nreplace example.com/transitive => ../right2\n",
        ),
        (
            "app2/main.go",
            "package main\n\nimport \"example.com/dep\"\n",
        ),
        ("fork/go.mod", "module example.com/dep\n"),
        (
            dependency,
            "package dep\n\nimport (\n\t\"fmt\"\n\t\"example.com/transitive\"\n)\n",
        ),
        ("right1/t.go", "package transitive\n"),
        ("right2/t.go", "package transitive\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result)
            .into_iter()
            .filter(|edge| edge.source_key == dependency)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([import(dependency, external("fmt"))])
    );
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            dependency,
            "ambiguous Go package import: example.com/transitive resolves differently in the builds that use this module: go.mod in app1, go.mod in app2",
        )])
    );
}

#[test]
fn go_workspace_rules_are_built_once_for_many_members_with_many_replacements() {
    let mut go_work = String::from("go 1.22\n\nuse (\n");
    let mut sources = Vec::new();
    for member in 0..500 {
        go_work.push_str(&format!("\t./m{member}\n"));
        let mut go_mod = format!("module example.com/m{member}\n\ngo 1.22\n\nreplace (\n");
        for replacement in 0..20 {
            go_mod.push_str(&format!(
                "\texample.com/dep{member}x{replacement} => example.com/fork{member}x{replacement} v1.0.0\n"
            ));
        }
        go_mod.push_str(")\n");
        sources.push((format!("m{member}/go.mod"), go_mod));
        sources.push((
            format!("m{member}/source.go"),
            format!("package m\n\nimport \"example.com/dep{member}x7\"\n"),
        ));
    }
    go_work.push_str(")\n");
    sources.push(("go.work".to_owned(), go_work));
    let borrowed = sources
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_str()))
        .collect::<Vec<_>>();
    let (files, tracked) = snapshot(&borrowed);

    let started = Instant::now();
    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);
    let elapsed = started.elapsed();

    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
    assert_eq!(go_imports_of(&result).len(), 500);
    assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
}

#[test]
fn go_workspace_members_take_precedence_over_version_specific_go_work_replacements() {
    let entry = "app/main.go";
    let (files, tracked) = snapshot(&[
        (
            "go.work",
            "use (\n\t./app\n\t./dep\n)\n\nreplace example.com/dep v1.0.0 => ./fork\n",
        ),
        (
            "app/go.mod",
            "module example.com/app\n\nrequire example.com/dep v1.0.0\n",
        ),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ("dep/go.mod", "module example.com/dep\n"),
        ("dep/dep.go", "package dep\n"),
        ("fork/go.mod", "module example.com/dep\n"),
        ("fork/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([import(entry, package("go:dep"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_workspace_imports_check_every_module_prefix_for_the_package() {
    let entry = "c/main.go";
    let cases = [
        (
            &["a/sub/pkg/pkg.go"][..],
            Some(import(entry, package("go:a/sub/pkg"))),
            None,
        ),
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
            ("go.work", "go 1.22\n\nuse (\n\t./a\n\t./b\n\t./c\n)\n"),
            ("a/go.mod", "module example.com/app\n\ngo 1.22\n"),
            ("b/go.mod", "module example.com/app/sub\n\ngo 1.22\n"),
            ("b/b.go", "package sub\n"),
            ("c/go.mod", "module example.com/tool\n\ngo 1.22\n"),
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
            resolved.into_iter().collect::<BTreeSet<_>>(),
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
