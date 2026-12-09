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
