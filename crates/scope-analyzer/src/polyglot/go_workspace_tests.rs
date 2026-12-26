use super::{tests::*, *};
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

    let result = analyze_go(&files, &tracked, MAX_EDGES);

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

        let result = analyze_go(&files, &tracked, MAX_EDGES);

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

    let result = analyze_go(&files, &tracked, MAX_EDGES);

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

    let result = analyze_go(&files, &tracked, MAX_EDGES);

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
    let result = analyze_go(&files, &tracked, MAX_EDGES);
    let elapsed = started.elapsed();

    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
    assert_eq!(go_imports_of(&result).len(), 500);
    assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
}

#[test]
fn go_vendor_listings_are_checked_against_their_own_build() {
    let member = "a/main.go";
    let solo = "solo/main.go";
    let source = "package main\n\nimport \"example.com/dep\"\n";
    let requires = |version: &str| {
        format!("module example.com/m\n\ngo 1.22\n\nrequire example.com/dep {version}\n")
    };
    let listing = |marker: &str, version: &str| {
        format!("{marker}# example.com/dep {version}\n## explicit\nexample.com/dep\n")
    };
    for (workspace_lists, solo_lists) in [("v1.1.0", "v1.0.0"), ("v1.0.0", "v1.1.0")] {
        let (files, tracked) = snapshot(&[
            ("go.work", "go 1.22\n\nuse (\n\t./a\n\t./b\n)\n"),
            (
                "vendor/modules.txt",
                &listing("## workspace\n", workspace_lists),
            ),
            ("vendor/example.com/dep/dep.go", "package dep\n"),
            ("a/go.mod", &requires("v1.0.0")),
            (member, source),
            ("b/go.mod", &requires("v1.1.0")),
            ("solo/go.mod", &requires("v1.1.0")),
            ("solo/vendor/modules.txt", &listing("", solo_lists)),
            ("solo/vendor/example.com/dep/dep.go", "package dep\n"),
            (solo, source),
        ]);

        let result = analyze_go(&files, &tracked, MAX_EDGES);

        let (resolved, stale, root) = if workspace_lists == "v1.1.0" {
            (
                import(member, package("go:vendor/example.com/dep")),
                solo,
                "solo",
            )
        } else {
            (
                import(solo, package("go:solo/vendor/example.com/dep")),
                member,
                ".",
            )
        };
        assert_eq!(go_imports_of(&result), BTreeSet::from([resolved]));
        assert_eq!(
            result.gaps,
            BTreeSet::from([gap(
                stale,
                &format!(
                    "Go package import example.com/dep cannot build because vendor/modules.txt in {root} is inconsistent with the module requirements or replacements"
                )
            )])
        );
    }
}

#[test]
fn go_vendor_listings_are_checked_once_for_many_members_with_many_imports() {
    let dependencies = 0..200;
    let mut go_work = String::from("go 1.22\n\nuse (\n");
    let mut modules_txt = String::from("## workspace\n");
    let mut requirements = String::new();
    let mut imports = String::new();
    let mut sources = Vec::new();
    for dependency in dependencies.clone() {
        modules_txt.push_str(&format!(
            "# example.com/dep{dependency} v1.0.0\n## explicit\nexample.com/dep{dependency}\n"
        ));
        requirements.push_str(&format!("\texample.com/dep{dependency} v1.0.0\n"));
        imports.push_str(&format!("\t\"example.com/dep{dependency}\"\n"));
        sources.push((
            format!("vendor/example.com/dep{dependency}/dep.go"),
            "package dep\n".to_owned(),
        ));
    }
    for member in 0..30 {
        go_work.push_str(&format!("\t./m{member}\n"));
        sources.push((
            format!("m{member}/go.mod"),
            format!("module example.com/m{member}\n\ngo 1.22\n\nrequire (\n{requirements})\n"),
        ));
        sources.push((
            format!("m{member}/source.go"),
            format!("package m\n\nimport (\n{imports})\n"),
        ));
    }
    go_work.push_str(")\n");
    sources.push(("go.work".to_owned(), go_work));
    sources.push(("vendor/modules.txt".to_owned(), modules_txt));
    let borrowed = sources
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_str()))
        .collect::<Vec<_>>();
    let (files, tracked) = snapshot(&borrowed);

    let started = Instant::now();
    let result = analyze_go(&files, &tracked, MAX_EDGES);
    let elapsed = started.elapsed();

    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
    assert_eq!(go_imports_of(&result).len(), 30 * dependencies.len());
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}
