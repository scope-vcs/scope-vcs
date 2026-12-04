use crate::{tests::*, *};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

fn include(source: &str, target: &str) -> AdapterEdge {
    edge(file(source), file(target), AdapterEdgeKind::Include)
}

fn reaches(result: &AdapterResult, from: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::from([(AdapterNodeKind::File, from.to_owned())]);
    let mut frontier = vec![(AdapterNodeKind::File, from.to_owned())];
    while let Some((kind, key)) = frontier.pop() {
        for edge in result
            .edges
            .iter()
            .filter(|edge| edge.source_kind == kind && edge.source_key == key)
        {
            let next = (edge.target_kind, edge.target_key.clone());
            if seen.insert(next.clone()) {
                frontier.push(next);
            }
        }
    }
    seen.into_iter()
        .filter(|(kind, _)| *kind == AdapterNodeKind::File)
        .map(|(_, key)| key)
        .collect()
}

#[test]
fn go_build_ignored_generators_stay_out_of_their_directory_package() {
    for constraint in [
        "//go:build ignore",
        "// +build ignore",
        "//go:build  ignore ",
    ] {
        let (files, tracked) = snapshot(&[
            ("go.mod", "module example.com/app\n"),
            (
                "main.go",
                "package main\n\nimport \"example.com/app/lib\"\n",
            ),
            ("lib/lib.go", "package lib\n"),
            (
                "lib/generate.go",
                &format!(
                    "// Copyright\n\n{constraint}\n\npackage main\n\nimport \"example.com/app/tools/gen\"\n"
                ),
            ),
            ("tools/gen/gen.go", "package gen\n"),
        ]);

        let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

        assert_eq!(
            reaches(&result, "main.go"),
            BTreeSet::from(["main.go".to_owned(), "lib/lib.go".to_owned()]),
            "{constraint}"
        );
        assert!(
            reaches(&result, "lib/generate.go").contains("tools/gen/gen.go"),
            "{constraint}"
        );
        assert_eq!(
            result
                .entries
                .iter()
                .map(|entry| entry.path.as_str())
                .collect::<Vec<_>>(),
            ["main.go"],
            "{constraint}"
        );
        assert!(result.analyzed_files.contains("lib/generate.go"));
        assert!(result.gaps.is_empty(), "{constraint}: {:?}", result.gaps);
    }
}

#[test]
fn go_build_constraints_other_than_ignore_keep_package_membership() {
    let (files, tracked) = snapshot(&[
        ("go.mod", "module example.com/app\n"),
        (
            "lib/linux.go",
            "//go:build linux && !ignore\n\npackage lib\n",
        ),
        ("lib/late.go", "package lib\n\n//go:build ignore\n"),
        (
            "lib/modern.go",
            "//go:build linux\n// +build ignore\n\npackage lib\n",
        ),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    for path in ["lib/linux.go", "lib/late.go", "lib/modern.go"] {
        assert!(
            result.edges.contains(&edge(
                package("go:lib"),
                file(path),
                AdapterEdgeKind::PackageMember
            )),
            "{path}"
        );
    }
}

#[test]
fn go_directories_holding_only_build_ignored_files_are_not_packages() {
    let (files, tracked) = snapshot(&[
        ("go.mod", "module example.com/app\n"),
        (
            "main.go",
            "package main\n\nimport \"example.com/app/gen\"\n",
        ),
        ("gen/gen.go", "//go:build ignore\n\npackage main\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            "main.go",
            "unresolved Go package import: example.com/app/gen"
        )])
    );
}

#[test]
fn go_embed_directives_include_matching_tracked_files() {
    let (files, tracked) = snapshot(&[
        (
            "cmd/main.go",
            concat!(
                "package main\n\n",
                "import (\n\t\"fmt\"\n\t_ \"embed\"\n)\n\n",
                "//go:embed assets/index.html\n",
                "var index string\n\n",
                "//go:embed static \"quoted name.txt\" `raw.txt`\n",
                "//go:embed all:hidden templates/*.tmpl t[a-b]?.sql\n",
                "//go:embed missing/*.css ../escape.txt\n",
                "//go:embed \"unterminated\n",
                "//go:embed bad[.txt\n",
            ),
        ),
        ("cmd/assets/index.html", ""),
        ("cmd/static/app.js", ""),
        ("cmd/static/css/site.css", ""),
        ("cmd/static/.hidden", ""),
        ("cmd/static/_draft/note.txt", ""),
        ("cmd/quoted name.txt", ""),
        ("cmd/raw.txt", ""),
        ("cmd/hidden/.env", ""),
        ("cmd/hidden/_partial.html", ""),
        ("cmd/templates/page.tmpl", ""),
        ("cmd/templates/.secret.tmpl", ""),
        ("cmd/templates/nested/deep.tmpl", ""),
        ("cmd/ta1.sql", ""),
        ("cmd/tc1.sql", ""),
        ("escape.txt", ""),
        (
            "other/main.go",
            "package main\n\n//go:embed ../escape.txt\n",
        ),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    let main = "cmd/main.go";
    let includes = result
        .edges
        .iter()
        .filter(|edge| edge.kind == AdapterEdgeKind::Include)
        .cloned()
        .collect::<BTreeSet<_>>();
    assert_eq!(
        includes,
        [
            "cmd/assets/index.html",
            "cmd/static/app.js",
            "cmd/static/css/site.css",
            "cmd/quoted name.txt",
            "cmd/raw.txt",
            "cmd/hidden/.env",
            "cmd/hidden/_partial.html",
            "cmd/templates/page.tmpl",
            "cmd/templates/.secret.tmpl",
            "cmd/ta1.sql",
        ]
        .into_iter()
        .map(|target| include(main, target))
        .collect()
    );
    assert_eq!(
        result.gaps,
        BTreeSet::from([
            gap(
                main,
                "Go embed pattern matches no tracked file: missing/*.css"
            ),
            gap(main, "invalid Go embed pattern: ../escape.txt"),
            gap(main, "invalid Go embed pattern: bad[.txt"),
            gap(
                main,
                "malformed Go embed directive: //go:embed \"unterminated"
            ),
        ])
    );
}

#[test]
fn go_embed_directories_stop_at_nested_module_boundaries() {
    let (files, tracked) = snapshot(&[
        ("go.mod", "module example.com/app\n"),
        (
            "main.go",
            "package main\n\nimport _ \"embed\"\n\n//go:embed assets\n//go:embed all:assets/sub\n",
        ),
        ("assets/index.html", ""),
        ("assets/sub/go.mod", "module example.com/sub\n"),
        ("assets/sub/private.html", ""),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    let includes = result
        .edges
        .iter()
        .filter(|edge| edge.kind == AdapterEdgeKind::Include)
        .cloned()
        .collect::<BTreeSet<_>>();
    assert_eq!(
        includes,
        BTreeSet::from([include("main.go", "assets/index.html")])
    );
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            "main.go",
            "Go embed pattern matches no tracked file: all:assets/sub"
        )])
    );
}

#[test]
fn go_embed_directive_text_inside_strings_and_block_comments_is_not_a_directive() {
    let (files, tracked) = snapshot(&[
        (
            "main.go",
            concat!(
                "package main\n\n",
                "import _ \"embed\"\n\n",
                "const page = `\n//go:embed assets/secret.html\n`\n\n",
                "/*\n//go:embed assets/secret.html\n*/\n\n",
                "var quoted = \"//go:embed assets/secret.html\"\n\n",
                "var trailing = 1 //go:embed assets/secret.html\n\n",
                "//go:embed assets/real.html\n",
                "var real string\n",
            ),
        ),
        ("assets/real.html", ""),
        ("assets/secret.html", ""),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        result
            .edges
            .iter()
            .filter(|edge| edge.kind == AdapterEdgeKind::Include)
            .cloned()
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([include("main.go", "assets/real.html")])
    );
    assert_eq!(result.gaps, BTreeSet::new());
}

#[test]
fn go_embed_glob_matching_stays_linear_for_backtracking_heavy_patterns() {
    let pattern = format!("{}b", "*a".repeat(30));
    let matching = format!("{}b", "a".repeat(63));
    let nonmatching = "a".repeat(64);
    let (files, tracked) = snapshot(&[
        (
            "main.go",
            &format!(
                "package main\n\nimport _ \"embed\"\n\n//go:embed {pattern}\nvar data string\n"
            ),
        ),
        (&matching, ""),
        (&nonmatching, ""),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        result
            .edges
            .iter()
            .filter(|edge| edge.kind == AdapterEdgeKind::Include)
            .cloned()
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([include("main.go", &matching)])
    );
    assert_eq!(result.gaps, BTreeSet::new());
}

#[test]
fn go_manifests_and_sources_with_a_byte_order_mark_keep_their_directives() {
    let (files, tracked) = snapshot(&[
        ("go.mod", "\u{feff}module example.com/app\n"),
        (
            "main.go",
            "\u{feff}package main\n\nimport \"example.com/app/lib\"\n",
        ),
        ("lib/lib.go", "package lib\n"),
        (
            "lib/generate.go",
            "\u{feff}//go:build ignore\n\npackage main\n",
        ),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        reaches(&result, "main.go"),
        BTreeSet::from(["main.go".to_owned(), "lib/lib.go".to_owned()])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_cgo_imports_report_a_coverage_gap_instead_of_an_external_package() {
    let (files, tracked) = snapshot(&[
        ("go.mod", "module example.com/app\n"),
        (
            "main.go",
            "package main\n\n/*\n#include \"values.h\"\n*/\nimport \"C\"\n\nimport \"fmt\"\n",
        ),
        ("values.h", "int value(void);\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            "main.go",
            "cgo import \"C\" may reference native C sources or headers not analyzed by the Go adapter"
        )])
    );
    assert!(
        result
            .edges
            .iter()
            .all(|edge| !(edge.target_kind == AdapterNodeKind::External && edge.target_key == "C")),
        "{:?}",
        result.edges
    );
    assert!(
        result
            .edges
            .iter()
            .any(|edge| edge.target_kind == AdapterNodeKind::External && edge.target_key == "fmt")
    );
}

#[test]
fn go_assembly_and_system_objects_join_their_package() {
    let (mut files, mut tracked) = snapshot(&[
        ("go.mod", "module example.com/app\n"),
        (
            "main.go",
            "package main\n\nfunc value() int\n\nfunc main() { println(value()) }\n",
        ),
        (
            "value_amd64.s",
            "#include \"textflag.h\"\n#include \"defs.h\"\n\nTEXT ·value(SB),NOSPLIT,$0-8\n\tRET\n",
        ),
        ("defs.h", "#define VALUE 42\n"),
        ("_scratch.s", "TEXT ·scratch(SB),$0\n"),
        ("ignored.s", "//go:build ignore\n\nTEXT ·ignored(SB),$0\n"),
        ("broken.s", "#include \"../missing.h\"\n"),
        ("rsrc_windows_amd64.syso", ""),
        ("orphan/orphan.s", "TEXT ·orphan(SB),$0\n"),
    ]);
    files.retain(|file| file.path != "rsrc_windows_amd64.syso");
    tracked.insert("unread.s".to_owned());

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    for path in [
        "value_amd64.s",
        "broken.s",
        "unread.s",
        "rsrc_windows_amd64.syso",
        "defs.h",
    ] {
        assert!(
            result.edges.contains(&edge(
                package("go:."),
                file(path),
                AdapterEdgeKind::PackageMember
            )),
            "{path}"
        );
    }
    assert!(result.edges.contains(&include("value_amd64.s", "defs.h")));
    let reachable = reaches(&result, "main.go");
    assert!(reachable.contains("value_amd64.s"));
    assert!(reaches(&result, "value_amd64.s").contains("main.go"));
    for path in ["_scratch.s", "ignored.s", "orphan/orphan.s"] {
        assert!(!reachable.contains(path), "{path}");
        assert!(
            !result.edges.iter().any(|edge| edge.target_key == path),
            "{path}"
        );
    }
    assert_eq!(
        result.gaps.iter().collect::<Vec<_>>(),
        [
            &AdapterGap {
                path: "broken.s".to_owned(),
                reason: "unresolved Go assembly #include: ../missing.h".to_owned(),
            },
            &AdapterGap {
                path: "unread.s".to_owned(),
                reason: "Go assembly content is not materialized; its build constraints and #include directives were not inspected".to_owned(),
            },
        ]
    );
}

#[test]
fn go_assembly_headers_are_followed_transitively_through_cycles() {
    let (mut files, mut tracked) = snapshot(&[
        ("go.mod", "module example.com/app\n"),
        ("main.go", "package main\n\nfunc main() {}\n"),
        ("value_amd64.s", "#include \"headers/a.h\"\n"),
        (
            "headers/a.h",
            "#include \"headers/b.h\"\n#include \"headers/huge.h\"\n",
        ),
        (
            "headers/b.h",
            "#include \"headers/a.h\"\n#include \"shared.h\"\n",
        ),
        (
            "shared.h",
            "#include \"textflag.h\"\n#include \"missing.h\"\n",
        ),
    ]);
    files.push(AdapterInputFile {
        path: "headers/huge.h".to_owned(),
        content: None,
    });
    tracked.insert("headers/huge.h".to_owned());

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    for (source, target) in [
        ("value_amd64.s", "headers/a.h"),
        ("headers/a.h", "headers/b.h"),
        ("headers/b.h", "headers/a.h"),
        ("headers/a.h", "headers/huge.h"),
        ("headers/b.h", "shared.h"),
    ] {
        assert!(
            result.edges.contains(&include(source, target)),
            "{source} -> {target}"
        );
    }
    assert_eq!(
        result.gaps.iter().collect::<Vec<_>>(),
        [
            &AdapterGap {
                path: "headers/huge.h".to_owned(),
                reason: "Go assembly header content is not materialized; its transitive #include directives were not inspected".to_owned(),
            },
            &AdapterGap {
                path: "shared.h".to_owned(),
                reason: "unresolved Go assembly #include: missing.h".to_owned(),
            },
        ]
    );
}

#[test]
fn go_assembly_includes_are_read_after_removing_comments() {
    let (files, tracked) = snapshot(&[
        ("go.mod", "module example.com/app\n"),
        ("main.go", "package main\n\nfunc main() {}\n"),
        (
            "value_amd64.s",
            "#include /* shared constants */ \"constants/value.h\"\n/*\n#include \"ignored.h\"\n*/\nDATA msg<>+0(SB)/8, $\"//x/*\"\n// #include \"ignored.h\"\n",
        ),
        ("constants/value.h", "#define VALUE 42\n"),
        ("ignored.h", ""),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert!(
        result
            .edges
            .contains(&include("value_amd64.s", "constants/value.h"))
    );
    assert!(
        !result
            .edges
            .contains(&include("value_amd64.s", "ignored.h"))
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn go_embed_resolution_stays_fast_with_many_literal_patterns() {
    let mut main = String::from("package main\n\nimport _ \"embed\"\n\n");
    let mut sources = vec![(
        "go.mod".to_owned(),
        "module example.com/app\n\ngo 1.22\n".to_owned(),
    )];
    for index in 0..5_000 {
        main.push_str(&format!("//go:embed assets/asset{index}.txt\n"));
        sources.push((format!("assets/asset{index}.txt"), String::new()));
        sources.push((format!("docs/page{index}.md"), String::new()));
    }
    main.push_str("//go:embed assets/asset1*.txt docs\nvar assets string\n");
    sources.push(("main.go".to_owned(), main));
    let borrowed = sources
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_str()))
        .collect::<Vec<_>>();
    let (files, tracked) = snapshot(&borrowed);

    let started = Instant::now();
    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);
    let elapsed = started.elapsed();

    let embedded = result
        .edges
        .iter()
        .filter(|edge| edge.kind == AdapterEdgeKind::Include)
        .map(|edge| edge.target_key.as_str())
        .collect::<BTreeSet<_>>();
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
    assert_eq!(embedded.len(), 10_000);
    assert_eq!(
        embedded
            .iter()
            .filter(|path| path.starts_with("assets/"))
            .count(),
        5_000
    );
    assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
}

#[test]
fn go_import_paths_with_string_escapes_resolve_their_decoded_value() {
    for spelling in [
        r"\x65xample.com/app/dep",
        r"\u0065xample.com/app/dep",
        r"\U00000065xample.com/app/dep",
        r"\145xample.com/app/dep",
    ] {
        let entry = "main.go";
        let source = format!("package main\n\nimport \"{spelling}\"\n");
        let (files, tracked) = snapshot(&[
            ("go.mod", "module example.com/app\n"),
            (entry, &source),
            ("dep/dep.go", "package dep\n"),
        ]);

        let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

        assert_eq!(
            go_imports_of(&result),
            BTreeSet::from([import(entry, package("go:dep"))]),
            "{spelling}"
        );
        assert!(result.gaps.is_empty(), "{spelling}: {:?}", result.gaps);
    }
}

#[test]
fn go_import_paths_with_invalid_string_escapes_are_gaps() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        ("go.mod", "module example.com/app\n"),
        (entry, "package main\n\nimport \"\\q/dep\"\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert!(go_imports_of(&result).is_empty());
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            entry,
            "undecodable Go import path literal: \"\\q/dep\""
        )])
    );
}
