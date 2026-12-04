use crate::{tests::*, *};
use std::collections::BTreeSet;

const ENTRY: &str = "main.go";

fn analyze(manifest: &str, fork: &str, imports: &str) -> AdapterResult {
    let (files, tracked) = snapshot(&[
        ("go.mod", manifest),
        (ENTRY, &format!("package main\n\nimport ({imports})\n")),
        ("fork/go.mod", fork),
        ("fork/fork.go", "package fmt\n"),
        ("fork/http/http.go", "package http\n"),
        ("fork/extra/extra.go", "package extra\n"),
        ("fork/json/json.go", "package json\n"),
        ("dep/go.mod", "module dep\n"),
        ("dep/dep.go", "package dep\n"),
    ]);
    analyze_go(&files, &tracked, MAX_ADAPTER_EDGES)
}

#[test]
fn go_standard_library_imports_ignore_unrequired_replacements() {
    for (manifest, fork, imports) in [
        (
            "module app\nreplace fmt => ./fork\n",
            "module fmt\n",
            "\"fmt\"",
        ),
        (
            "module app\nreplace net => ./fork\n",
            "module net\n",
            "\"net/http\"",
        ),
        (
            "module app\nreplace encoding => ./fork\n",
            "module encoding\n",
            "\"encoding/json\"",
        ),
        (
            "module app\nrequire net v0.0.0\nreplace net => ./fork\n",
            "module net\n",
            "\"net/url\"",
        ),
    ] {
        let result = analyze(manifest, fork, imports);
        let import_path = imports.trim_matches('"');

        assert_eq!(
            go_imports_of(&result),
            BTreeSet::from([import(ENTRY, external(import_path))]),
            "{manifest}"
        );
        assert!(result.gaps.is_empty(), "{manifest}: {:?}", result.gaps);
    }
}

#[test]
fn go_standard_library_imports_also_provided_by_the_build_are_ambiguous() {
    for (manifest, fork, imports, directory) in [
        (
            "module app\nrequire fmt v0.0.0\nreplace fmt => ./fork\n",
            "module fmt\n",
            "\"fmt\"",
            "fork",
        ),
        (
            "module app\nrequire net v0.0.0\nreplace net => ./fork\n",
            "module net\n",
            "\"net/http\"",
            "fork/http",
        ),
    ] {
        let result = analyze(manifest, fork, imports);
        let import_path = imports.trim_matches('"');

        assert!(go_imports_of(&result).is_empty(), "{manifest}");
        assert_eq!(
            result.gaps,
            BTreeSet::from([gap(
                ENTRY,
                &format!(
                    "ambiguous Go package import: {import_path} matches modules in the Go standard library, {directory}"
                ),
            )]),
            "{manifest}"
        );
    }
}

#[test]
fn go_non_standard_paths_under_standard_prefixes_and_dotless_modules_still_resolve() {
    let result = analyze(
        "module app\nrequire net v0.0.0\nreplace net => ./fork\nreplace dep => ./dep\n",
        "module net\n",
        "\"net/extra\"; \"dep\"",
    );

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([
            import(ENTRY, package("go:fork/extra")),
            import(ENTRY, package("go:dep")),
        ])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_standard_library_imports_shadowed_by_the_main_module_are_ambiguous() {
    let entry = "cmd/main.go";
    let (files, tracked) = snapshot(&[
        ("go.mod", "module fmt\n"),
        ("fmt.go", "package fmt\n"),
        (entry, "package main\n\nimport \"fmt\"\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert!(go_imports_of(&result).is_empty());
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            entry,
            "ambiguous Go package import: fmt matches modules in the Go standard library, .",
        )])
    );
}
