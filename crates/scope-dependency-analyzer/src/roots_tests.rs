use super::*;
use crate::{SnapshotManifest, SnapshotManifestEntry, write_snapshot_manifest};
use scope_domain::{
    dependency_analysis::StoredDependencyAnalysis,
    dependency_graph::{DependencyGraph, FileReachabilityStatus, ReachabilityProfile},
};
use std::{collections::HashSet, path::PathBuf, process::Command};

fn write(root: &Path, path: &str, contents: &str) {
    let absolute = root.join(path);
    fs::create_dir_all(absolute.parent().unwrap()).unwrap();
    fs::write(absolute, contents).unwrap();
}

fn found(roots: &[DependencyRoot]) -> Vec<(&str, DependencyRootKind, &str)> {
    roots
        .iter()
        .map(|root| (root.path.as_str(), root.kind, root.source.as_str()))
        .collect()
}

fn gap_paths(discovery: &RootDiscovery) -> Vec<&str> {
    discovery.gaps.iter().map(|gap| gap.path.as_str()).collect()
}

fn config(roots: &str) -> RepoConfig {
    let views = serde_json::to_string(&scope_domain::views::Views::builtin()).unwrap();
    let views = &views[1..views.len() - 1];
    RepoConfig::parse_json(
        format!(
            r#"{{"kind":"scope.repo-config","version":5,{views},"files":{{"default":"public"}},"dependencies":{{"roots":{roots}}}}}"#
        )
        .as_bytes(),
    )
    .unwrap()
}

#[test]
fn package_fields_scripts_workflows_conventions_and_config_become_roots() {
    let snapshot = tempfile::tempdir().unwrap();
    let root = snapshot.path();
    write(
        root,
        "package.json",
        r#"{
            "main": "./src/index",
            "bin": {"tool": "bin/tool.js"},
            "exports": {
                ".": {"import": "./src/esm.mjs", "types": "./types/index.d.ts"},
                "./feature/*": "./src/features/*.ts"
            },
            "scripts": {
                "gen": "node scripts/gen.mjs && tsx ./scripts/other.ts --flag=1",
                "test": "node --test \"dist/**/*.test.js\"",
                "escape": "node ../outside.js"
            }
        }"#,
    );
    write(root, "packages/lib/package.json", r#"{"module": "./src"}"#);
    write(
        root,
        ".github/workflows/ci.yml",
        "jobs:\n  check:\n    steps:\n      - run: node tools/check.mjs\n      - working-directory: web\n        run: node scripts/build.ts\n",
    );
    for path in [
        "src/index.ts",
        "src/esm.mjs",
        "src/features/a.ts",
        "bin/tool.js",
        "scripts/gen.mjs",
        "scripts/other.ts",
        "packages/lib/src/index.js",
        "tools/check.mjs",
        "tools/extra.ts",
        "web/scripts/build.ts",
        "web/src/routes/index.tsx",
        "src/util.test.ts",
    ] {
        write(root, path, "export {};\n");
    }

    let roots = discover_js_ts_roots(root, None, Some(&config(r#"["/tools/**"]"#))).roots;

    use DependencyRootKind::{Configured, FrameworkRoute, PackageEntry, Script, Test, Workflow};
    let workflow = ".github/workflows/ci.yml";
    let configured = "repo config dependencies.roots /tools/**";
    assert_eq!(
        found(&roots),
        [
            (workflow, Workflow, "workflow file convention"),
            ("bin/tool.js", PackageEntry, "package.json#bin.tool"),
            (
                "packages/lib/src/index.js",
                PackageEntry,
                "packages/lib/package.json#module"
            ),
            ("scripts/gen.mjs", Script, "package.json#scripts.gen"),
            ("scripts/other.ts", Script, "package.json#scripts.gen"),
            ("src/esm.mjs", PackageEntry, "package.json#exports"),
            ("src/features/a.ts", PackageEntry, "package.json#exports"),
            ("src/index.ts", PackageEntry, "package.json#main"),
            ("src/util.test.ts", Test, "test file convention"),
            ("tools/check.mjs", Workflow, workflow),
            ("tools/check.mjs", Configured, configured),
            ("tools/extra.ts", Configured, configured),
            ("web/scripts/build.ts", Workflow, workflow),
            (
                "web/src/routes/index.tsx",
                FrameworkRoute,
                "src/routes convention"
            ),
        ]
    );
    assert_eq!(
        discover_js_ts_roots(root, None, None).roots.len(),
        roots.len() - 2
    );
}

#[test]
fn scripts_naming_module_and_jsx_extensions_become_roots() {
    let snapshot = tempfile::tempdir().unwrap();
    let root = snapshot.path();
    write(
        root,
        "package.json",
        r#"{"scripts": {"check": "tsx tools/check.mts && node tools/legacy.cts && node tools/view.jsx"}}"#,
    );
    for path in ["tools/check.mts", "tools/legacy.cts", "tools/view.jsx"] {
        write(root, path, "export {};\n");
    }

    let roots = discover_js_ts_roots(root, None, None).roots;

    use DependencyRootKind::Script;
    assert_eq!(
        found(&roots),
        [
            ("tools/check.mts", Script, "package.json#scripts.check"),
            ("tools/legacy.cts", Script, "package.json#scripts.check"),
            ("tools/view.jsx", Script, "package.json#scripts.check"),
        ]
    );
}

#[test]
fn unmaterialized_manifests_are_never_read_and_symlinked_snapshots_yield_no_roots() {
    let snapshot = tempfile::tempdir().unwrap();
    let root = snapshot.path();
    write(root, "package.json", r#"{"main": "src/index.ts"}"#);
    write(root, "src/index.ts", "export {};\n");
    let manifest_directory = tempfile::tempdir().unwrap();
    let manifest = manifest_directory.path().join("manifest.json");
    let entry = |path: &str, materialized: bool| SnapshotManifestEntry {
        path: path.into(),
        size_bytes: if materialized {
            fs::metadata(root.join(path)).unwrap().len()
        } else {
            0
        },
        materialized,
    };
    write_snapshot_manifest(
        &manifest,
        &SnapshotManifest {
            files: vec![entry("package.json", false), entry("src/index.ts", true)],
        },
    )
    .unwrap();
    let unread = discover_js_ts_roots(root, Some(&manifest), None);
    assert!(unread.roots.is_empty());
    assert_eq!(gap_paths(&unread), ["package.json"]);

    write_snapshot_manifest(
        &manifest,
        &SnapshotManifest {
            files: vec![entry("package.json", true), entry("src/index.ts", false)],
        },
    )
    .unwrap();
    assert_eq!(
        found(&discover_js_ts_roots(root, Some(&manifest), None).roots),
        [(
            "src/index.ts",
            DependencyRootKind::PackageEntry,
            "package.json#main"
        )]
    );

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("src/index.ts"), root.join("src/link.ts")).unwrap();
        let rejected = discover_js_ts_roots(root, None, None);
        assert!(rejected.roots.is_empty());
        assert_eq!(gap_paths(&rejected), ["."]);
    }
}

#[test]
fn dogfood_discovers_this_repositorys_web_routes_scripts_and_tests() {
    let web = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../web");
    let listed = Command::new("git")
        .arg("-C")
        .arg(&web)
        .args(["ls-files", "-z"])
        .output()
        .unwrap();
    assert!(listed.status.success());
    let tracked = String::from_utf8(listed.stdout)
        .unwrap()
        .split('\0')
        .filter(|path| !path.is_empty() && web.join(path).is_file())
        .map(String::from)
        .collect::<Vec<_>>();
    let files = tracked
        .iter()
        .map(|path| {
            let materialized = is_package_manifest(path);
            SnapshotManifestEntry {
                path: path.clone(),
                size_bytes: if materialized {
                    fs::metadata(web.join(path)).unwrap().len()
                } else {
                    0
                },
                materialized,
            }
        })
        .collect();
    let manifest_directory = tempfile::tempdir().unwrap();
    let manifest = manifest_directory.path().join("manifest.json");
    write_snapshot_manifest(&manifest, &SnapshotManifest { files }).unwrap();

    let roots = discover_js_ts_roots(&web, Some(&manifest), None).roots;

    let tracked = tracked.iter().map(String::as_str).collect::<HashSet<_>>();
    assert!(
        roots
            .iter()
            .all(|root| tracked.contains(root.path.as_str()))
    );
    let has = |path: &str, kind: DependencyRootKind| {
        roots
            .iter()
            .any(|root| root.path == path && root.kind == kind)
    };
    assert!(has(
        "src/routes/$owner.tsx",
        DependencyRootKind::FrameworkRoute
    ));
    assert!(has(
        "src/routes/__root.tsx",
        DependencyRootKind::FrameworkRoute
    ));
    assert!(has("vite.config.ts", DependencyRootKind::FrameworkRoute));
    assert!(has(
        "scripts/conventions.test.mjs",
        DependencyRootKind::Test
    ));
    assert!(has(
        "src/analytics/client.test.ts",
        DependencyRootKind::Test
    ));
    assert!(
        roots
            .iter()
            .any(|root| root.path == "scripts/generate-api-contract.mjs"
                && root.kind == DependencyRootKind::Script
                && root.source == "package.json#scripts.generate:api-contract")
    );
    assert!(!roots.iter().any(|root| root.path.contains("node_modules")));
}

#[test]
fn snapshot_analysis_reports_content_discovered_roots_without_repo_config() {
    let snapshot = tempfile::tempdir().unwrap();
    let root = snapshot.path();
    write(root, "package.json", r#"{"main": "./src/custom-entry.ts"}"#);
    write(root, "src/custom-entry.ts", "import './util';\n");
    write(root, "src/util.ts", "export {};\n");
    write(
        root,
        ".github/workflows/ci.yml",
        "jobs:\n  check:\n    steps:\n      - run: node tools/check.mjs\n",
    );
    write(root, "tools/check.mjs", "");
    let output = crate::analyze_snapshot(root);
    assert_eq!(
        found(&output.discovered_roots),
        [
            (
                ".github/workflows/ci.yml",
                DependencyRootKind::Workflow,
                "workflow file convention"
            ),
            (
                "src/custom-entry.ts",
                DependencyRootKind::PackageEntry,
                "package.json#main"
            ),
            (
                "tools/check.mjs",
                DependencyRootKind::Workflow,
                ".github/workflows/ci.yml"
            ),
        ]
    );
}

#[test]
fn invalid_package_manifest_becomes_a_gap_that_blocks_no_known_references() {
    let snapshot = tempfile::tempdir().unwrap();
    let root = snapshot.path();
    write(root, "package.json", r#"{"main": "./src/index.ts","#);
    write(root, "src/index.ts", "export {};\n");
    write(root, "src/unused.ts", "export {};\n");
    write(root, "src/routes/home.ts", "export {};\n");

    let discovery = discover_js_ts_roots(root, None, None);

    assert_eq!(gap_paths(&discovery), ["package.json"]);
    assert!(discovery.gaps[0].reason.contains("not valid JSON"));
    let output = crate::analyze_snapshot(root);
    assert!(
        output
            .gaps
            .iter()
            .any(|gap| gap.path == "package.json" && gap.reason == discovery.gaps[0].reason)
    );
    let analysis = StoredDependencyAnalysis::from_output("commit", output).unwrap();
    let graph = DependencyGraph::from_analysis(&analysis);
    let reachability = graph.compute_reachability(&discovery.roots, ReachabilityProfile::All);
    assert_eq!(
        reachability.entry("src/unused.ts").unwrap().status,
        FileReachabilityStatus::UnknownDueToGaps
    );
    assert_eq!(reachability.no_known_references_count, 0);
}

#[test]
fn single_wildcard_exports_expand_over_tracked_files_and_multi_wildcards_are_gaps() {
    let snapshot = tempfile::tempdir().unwrap();
    let root = snapshot.path();
    write(
        root,
        "packages/ui/package.json",
        r#"{"exports": {
            "./components/*": "./src/components/*.js",
            "./internal/*": null,
            "./*/legacy/*": "./src/*/legacy/*.js"
        }}"#,
    );
    for path in [
        "packages/ui/src/components/button.js",
        "packages/ui/src/components/forms/input.js",
        "packages/ui/src/components/button.css",
        "packages/ui/src/other/legacy/old.js",
        "src/components/outside.js",
    ] {
        write(root, path, "export {};\n");
    }

    let discovery = discover_js_ts_roots(root, None, None);

    assert_eq!(
        found(&discovery.roots),
        [
            (
                "packages/ui/src/components/button.js",
                DependencyRootKind::PackageEntry,
                "packages/ui/package.json#exports"
            ),
            (
                "packages/ui/src/components/forms/input.js",
                DependencyRootKind::PackageEntry,
                "packages/ui/package.json#exports"
            ),
        ]
    );
    assert_eq!(gap_paths(&discovery), ["packages/ui/package.json"]);
    assert!(discovery.gaps[0].reason.contains("more than one wildcard"));
}

#[test]
fn duplicate_and_oversized_wildcard_exports_are_deduplicated_and_bounded() {
    let snapshot = tempfile::tempdir().unwrap();
    let root = snapshot.path();
    let entries = (0..500)
        .map(|index| format!(r#""./alias-{index}/*": "./src/*.ts""#))
        .collect::<Vec<_>>()
        .join(",");
    write(
        root,
        "package.json",
        &format!(r#"{{"exports":{{{entries}}}}}"#),
    );
    for index in 0..5 {
        write(root, &format!("src/mod_{index}.ts"), "export {};\n");
    }

    let discovery = discover_js_ts_roots(root, None, None);
    assert_eq!(discovery.roots.len(), 5);
    assert!(discovery.gaps.is_empty());

    let inventory = snapshot::inventory(root, None).ok().unwrap();
    let mut gaps = Vec::new();
    let bounded = expand_export_patterns(
        &inventory,
        "",
        "package.json",
        &["./src/*.ts", "./src/*.ts"],
        1,
        2,
        &mut gaps,
    );
    assert_eq!(bounded.len(), 2);
    assert_eq!(gaps.len(), 1);
    assert!(gaps[0].reason.contains("exceeded 2 matched files"));
}
