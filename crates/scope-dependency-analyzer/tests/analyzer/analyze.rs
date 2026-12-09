use crate::support::*;
use scope_domain::dependency_analysis::{DEPENDENCY_ANALYZER_VERSION, DependencyEdgeKind::*};
use tempfile::TempDir;

#[test]
fn retains_static_import_forms_and_deduplicates_relative_and_aliased_targets() {
    let output = analyze(&fixture("static"));

    assert_eq!(output.analyzer_version, DEPENDENCY_ANALYZER_VERSION);
    assert_eq!(output.gaps, []);
    let pricing = "src/private/pricing.ts";
    assert_eq!(
        output.edges,
        [
            edge("src/public/alias.ts", pricing, Import),
            edge("src/public/direct.ts", pricing, Import),
            edge("src/public/duplicate.ts", pricing, Import),
            edge("src/public/literal-dynamic.ts", pricing, DynamicImport),
            edge("src/public/namespace.ts", pricing, Import),
            edge("src/public/reexport.ts", pricing, ReExport),
            edge("src/public/require.cjs", pricing, Require),
            edge(
                "src/public/side-effect.ts",
                "src/private/init.ts",
                SideEffectImport
            ),
            edge("src/public/type.ts", pricing, TypeImport),
        ]
    );
    assert!(
        output
            .analyzed_files
            .iter()
            .all(|path| !path.starts_with('/'))
    );
}

#[test]
fn keeps_known_edges_while_reporting_unresolved_nonliteral_and_syntax_gaps() {
    let output = analyze(&fixture("incomplete"));

    assert_eq!(
        output.edges,
        [edge("src/public/known.ts", "src/private/value.ts", Import)]
    );
    assert!(has_gap(&output, "src/public/missing.ts", |reason| reason
        .starts_with("unresolved import:")));
    let runtime = "src/public/runtime.ts";
    assert!(has_gap(&output, runtime, |reason| reason
        == "non-literal dynamic import"));
    assert!(has_gap(&output, runtime, |reason| reason == "non-literal require"));
    assert!(has_gap(&output, "src/public/syntax-error.ts", |reason| {
        reason.starts_with("syntax error:")
    }));
}

#[cfg(unix)]
#[test]
fn refuses_symbolic_links_instead_of_following_snapshot_escapes() {
    let outside = TempDir::new().unwrap();
    let root = repository(&[("src/main.ts", "export const safe = true;\n")]);
    std::os::unix::fs::symlink(
        outside.path().join("outside.ts"),
        root.path().join("src/escape.ts"),
    )
    .unwrap();

    let output = analyze(root.path());

    assert_eq!(output.analyzed_files, Vec::<String>::new());
    assert_eq!(output.edges, []);
    assert_eq!(
        output.gaps,
        [gap(".", "symbolic links are not analyzed: src/escape.ts")]
    );
}

#[test]
fn reports_imports_resolving_outside_the_snapshot_without_an_edge() {
    let parent = repository(&[
        ("outside.ts", "export const outside = true;\n"),
        (
            "repo/src/main.ts",
            "import { outside } from '../../outside';\nexport const escaped = outside;\n",
        ),
    ]);

    let output = analyze(&parent.path().join("repo"));

    assert_eq!(output.edges, []);
    assert_eq!(
        output.gaps,
        [gap(
            "src/main.ts",
            "resolved target escapes snapshot: ../../outside"
        )]
    );
}

#[cfg(unix)]
#[test]
fn never_reads_through_symbolic_links_in_ignored_directories() {
    let outside = repository(&[("manifest.json", r#"{"main":"../../src/target.ts"}"#)]);
    let root = repository(&[
        ("src/main.ts", "import value from 'linked';\n"),
        ("src/target.ts", "export default 1;\n"),
    ]);
    std::fs::create_dir_all(root.path().join("node_modules/linked")).unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("manifest.json"),
        root.path().join("node_modules/linked/package.json"),
    )
    .unwrap();

    let output = analyze(root.path());

    assert_eq!(output.edges, []);
    assert_eq!(output.gaps, []);
}
