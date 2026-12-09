use crate::support::*;
use scope_domain::dependency_analysis::DependencyEdgeKind::*;
use std::fs;
use tempfile::TempDir;

#[test]
fn resolves_aliases_inherited_from_a_parent_config() {
    for name in ["monorepo", "inherited-base-url"] {
        let output = analyze(&fixture(name));
        assert_eq!(output.gaps, [], "{name}");
        assert_eq!(
            output.edges,
            [edge(
                "packages/app/src/main.ts",
                "packages/shared/src/value.ts",
                Import
            )],
            "{name}"
        );
    }
}

#[test]
fn rejects_extended_configs_outside_the_snapshot_and_keeps_relative_edges() {
    let parent = repository(&[
        (
            "outside.json",
            r#"{"compilerOptions":{"paths":{"@secret":["../outside.ts"]}}}"#,
        ),
        (
            "repo/tsconfig.json",
            "{ // JSONC is accepted\n \"extends\": \"../outside.json\",\n}\n",
        ),
        ("repo/src/main.ts", "import './value';\n"),
        ("repo/src/value.ts", "export const value = 1;\n"),
    ]);

    let output = analyze(&parent.path().join("repo"));

    assert_eq!(
        output.edges,
        [edge("src/main.ts", "src/value.ts", SideEffectImport)]
    );
    assert!(has_gap(&output, "tsconfig.json", |reason| reason
        .contains("escapes snapshot")));
}

#[test]
fn installed_extended_configs_never_reach_outside_the_snapshot() {
    let parent = TempDir::new().unwrap();
    let outside = parent.path().join("outside.json");
    let redirect = parent.path().join("repo/redirect.ts");
    write_files(
        parent.path(),
        &[
            (
                "outside.json",
                &format!(
                    r#"{{"compilerOptions":{{"paths":{{"@x":["{}"]}}}}}}"#,
                    redirect.display()
                ),
            ),
            ("repo/tsconfig.json", r#"{"extends":"base"}"#),
            (
                "repo/base.json",
                r#"{"compilerOptions":{"paths":{"@x":["./value.ts"]}}}"#,
            ),
            (
                "repo/node_modules/base/package.json",
                r#"{"name":"base","exports":"./tsconfig.json"}"#,
            ),
            (
                "repo/node_modules/base/tsconfig.json",
                &format!(r#"{{"extends":"{}"}}"#, outside.display()),
            ),
            ("repo/entry.ts", "import { value } from '@x';\n"),
            ("repo/value.ts", "export {};\n"),
            ("repo/redirect.ts", "export {};\n"),
        ],
    );

    let output = analyze(&parent.path().join("repo"));

    assert_eq!(output.gaps, []);
    assert_eq!(output.edges, [edge("entry.ts", "value.ts", Import)]);
}

#[test]
fn rejects_path_aliases_that_point_outside_the_snapshot() {
    let root = repository(&[
        (
            "tsconfig.json",
            r#"{"compilerOptions":{"baseUrl":".","paths":{"@outside/*":["../outside/*"]}}}"#,
        ),
        ("src/main.ts", "export const ok = true;\n"),
    ]);

    let output = analyze(root.path());

    assert!(has_gap(&output, "tsconfig.json", |reason| reason
        .contains("escapes its root")));
}

#[test]
fn root_dirs_cannot_resolve_outside_the_snapshot() {
    let root = repository(&[
        (
            "tsconfig.json",
            r#"{"compilerOptions":{"rootDirs":[".","../outside"]}}"#,
        ),
        ("entry.ts", "export {};\n"),
    ]);

    let output = analyze(root.path());

    assert!(has_gap(&output, "tsconfig.json", |reason| reason
        .starts_with("invalid TypeScript config:")));
}

#[test]
fn branching_alias_chains_stop_at_the_expansion_budget() {
    let root = TempDir::new().unwrap();
    let branch = fs::canonicalize(root.path()).unwrap().join("x");
    write_files(
        root.path(),
        &[
            (
                "tsconfig.json",
                &format!(
                    r#"{{"compilerOptions":{{"paths":{{"@x":["x"],"{}*":["x*a","x*b","x*c"]}}}}}}"#,
                    branch.display()
                ),
            ),
            ("entry.ts", "import '@x';\n"),
        ],
    );

    let output = analyze(root.path());

    assert_eq!(output.edges, []);
    assert_eq!(
        output.gaps,
        [gap("entry.ts", "unresolved side-effect-import: @x")]
    );
}
