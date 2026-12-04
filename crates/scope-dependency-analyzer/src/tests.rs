use super::*;
use crate::snapshot_file_system::SnapshotFileSystem;
use oxc_resolver::FileSystem;
use scope_domain::dependency_analysis::{DependencyEdge, DependencyEdgeKind};
use std::{fs, io, ops::Range};

fn edge(source_path: impl Into<String>, target_path: impl Into<String>) -> DependencyEdge {
    DependencyEdge {
        source_path: source_path.into(),
        target_path: target_path.into(),
        kind: DependencyEdgeKind::Import,
    }
}

fn output_with_reason(reason: String) -> AnalyzerOutput {
    AnalyzerOutput {
        gaps: vec![DependencyGap {
            path: "src/main.ts".into(),
            reason,
        }],
        ..incomplete_base()
    }
}

#[test]
fn oversized_results_keep_files_and_the_longest_fitting_edge_prefix() {
    let name = "directory/".repeat(90);
    let source = format!("{name}main.ts");
    let edges = (0..5_000)
        .map(|index| edge(source.clone(), format!("{name}{index:04}.png")))
        .collect::<Vec<_>>();
    let analyzed_files = vec![source.clone()];
    let unsupported_files = vec!["src/config.py".into()];
    let existing_gap = DependencyGap {
        path: source,
        reason: "unresolved import: ./missing".into(),
    };
    let output = AnalyzerOutput {
        analyzed_files: analyzed_files.clone(),
        unsupported_files: unsupported_files.clone(),
        edges: edges.clone(),
        gaps: vec![existing_gap.clone()],
        ..incomplete_base()
    };
    assert!(serialized_len(&output) > MAX_OUTPUT_BYTES);

    let mut bounded = within_output_budget(output);

    assert!(serialized_len(&bounded) <= MAX_OUTPUT_BYTES);
    assert_eq!(bounded.analyzed_files, analyzed_files);
    assert_eq!(bounded.unsupported_files, unsupported_files);
    assert_eq!(
        bounded.gaps,
        [
            repository_gap("Dependency results were truncated at the 8 MiB output limit.".into()),
            existing_gap,
        ]
    );
    let retained = bounded.edges.len();
    assert!(retained > 0 && retained < edges.len());
    assert_eq!(bounded.edges, edges[..retained]);
    bounded.edges.push(edges[retained].clone());
    assert!(serialized_len(&bounded) > MAX_OUTPUT_BYTES);
}

#[test]
fn output_budget_counts_utf8_bytes() {
    let overhead = serialized_len(&output_with_reason(String::new()));
    let fitting = output_with_reason("é".repeat((MAX_OUTPUT_BYTES - overhead) / 2));
    assert_eq!(within_output_budget(fitting.clone()), fitting);

    let mut oversized = fitting;
    oversized.gaps[0].reason.push('é');
    let edge = edge("src/main.ts", "src/client.ts");
    oversized.edges.push(edge.clone());
    let bounded = within_output_budget(oversized);
    assert_eq!(bounded.gaps.len(), 1);
    assert_eq!(bounded.gaps[0].path, ".");
    assert_eq!(bounded.edges, [edge]);
}

#[cfg(target_os = "linux")]
#[test]
fn analysis_over_its_memory_limit_fails_in_the_child_process() {
    const CHILD_SNAPSHOT: &str = "SCOPE_ANALYZER_MEMORY_TEST_SNAPSHOT";
    const SMALL_LIMIT_BYTES: u64 = 64 * 1024 * 1024;
    if let Some(snapshot) = std::env::var_os(CHILD_SNAPSHOT) {
        let arguments = [OsString::from("scope"), ANALYZE_COMMAND.into(), snapshot];
        let code = run_analysis_command(arguments.into_iter(), SMALL_LIMIT_BYTES);
        std::process::exit(if code == Some(ExitCode::SUCCESS) {
            0
        } else {
            2
        });
    }

    let snapshot = tempfile::TempDir::new().unwrap();
    let source = (0..24_000)
        .map(|index| format!("export const value{index} = {{ items: [1, 2, 3], scale: (x: number) => x * {index} }};\n"))
        .collect::<String>();
    for index in 0..4 {
        std::fs::write(
            snapshot.path().join(format!("generated{index}.ts")),
            &source,
        )
        .unwrap();
    }
    assert_eq!(analyze_snapshot(snapshot.path()).analyzed_files.len(), 4);

    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::analysis_over_its_memory_limit_fails_in_the_child_process",
            "--test-threads=1",
        ])
        .env(CHILD_SNAPSHOT, snapshot.path())
        .output()
        .unwrap();

    assert!(!child.status.success(), "{child:?}");
    assert!(
        String::from_utf8_lossy(&child.stderr).contains("memory allocation"),
        "{}",
        String::from_utf8_lossy(&child.stderr)
    );
}

#[test]
fn edge_overflow_retains_the_same_sorted_prefix_across_reduction_orders() {
    let edge_at = |index| {
        edge(
            format!("src/{:02}.ts", index / 1_000),
            format!("assets/{:03}.png", index % 1_000),
        )
    };
    let partition = |range: Range<usize>| {
        let mut findings = Findings::default();
        range
            .rev()
            .map(edge_at)
            .for_each(|edge| findings.add_edge(edge));
        findings
    };
    let overflowing = || partition(2..limits::MAX_EDGES + 25);
    let mut left = overflowing();
    left.merge(partition(0..5));
    left.merge(partition(4..10));

    let mut right = partition(4..10);
    right.merge(overflowing());
    let mut first = partition(0..5);
    first.merge(right);

    let (edges, gaps) = left.into_parts();
    assert_eq!(
        edges,
        (0..limits::MAX_EDGES).map(edge_at).collect::<Vec<_>>()
    );
    assert_eq!(
        gaps,
        [repository_gap(
            "dependency edge limit exceeded (25000)".into()
        )]
    );
    assert_eq!(first.into_parts(), (edges, gaps));
}

#[test]
fn bounded_gaps_match_collecting_everything_then_truncating() {
    let gaps = (0..limits::MAX_GAPS + 25)
        .rev()
        .map(|index| DependencyGap {
            path: format!("src/{:05}.ts", index % (limits::MAX_GAPS / 2)),
            reason: format!("unresolved import: ./{index}"),
        })
        .collect::<Vec<_>>();
    let mut findings = Findings::default();
    gaps.iter().cloned().for_each(|gap| findings.add_gap(gap));

    let mut expected = gaps;
    expected.sort();
    expected.dedup();
    expected.truncate(limits::MAX_GAPS - 1);
    expected.push(repository_gap(format!(
        "coverage gap limit exceeded ({})",
        limits::MAX_GAPS
    )));
    let (_, gaps) = findings.into_parts();
    assert_eq!(gaps, expected);
}

fn write_manifest(parent: &Path, files: &[(&str, u64, bool)]) -> PathBuf {
    let manifest = SnapshotManifest {
        files: files
            .iter()
            .map(|&(path, size_bytes, materialized)| SnapshotManifestEntry {
                path: path.into(),
                size_bytes,
                materialized,
            })
            .collect(),
    };
    let path = parent.join(SNAPSHOT_MANIFEST_FILE);
    write_snapshot_manifest(&path, &manifest).unwrap();
    path
}

#[test]
fn manifest_paths_resolve_without_exposing_unmaterialized_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source");
    fs::create_dir_all(source.join("src")).unwrap();
    let main = "import value from './value';\nimport logo from '../assets/logo.png';\n";
    let value = "export default 42;\n";
    fs::write(source.join("src/main.ts"), main).unwrap();
    fs::write(source.join("src/value.ts"), value).unwrap();
    let manifest = write_manifest(
        directory.path(),
        &[
            ("src/value.ts", value.len() as u64, true),
            ("assets/logo.png", 70_000_000, false),
            ("tools/helper.py", 28, false),
            ("src/main.ts", main.len() as u64, true),
        ],
    );

    let output = analyze_snapshot_with_manifest(&source, &manifest);
    assert_eq!(output.analyzed_files, ["src/main.ts", "src/value.ts"]);
    assert_eq!(output.unsupported_files, ["tools/helper.py"]);
    assert_eq!(
        output.edges,
        [
            edge("src/main.ts", "assets/logo.png"),
            edge("src/main.ts", "src/value.ts"),
        ]
    );
    assert!(output.gaps.is_empty(), "{:?}", output.gaps);

    let walked = analyze_snapshot(&source);
    assert!(walked.unsupported_files.is_empty());
    assert_eq!(walked.edges, [edge("src/main.ts", "src/value.ts")]);
    assert_eq!(walked.gaps.len(), 1);

    let inventory = snapshot::inventory(&source, Some(&manifest))
        .map_err(String::from)
        .unwrap();
    let file_system = SnapshotFileSystem::new(&inventory, vec![]);
    let asset = inventory.root.join("assets/logo.png");
    assert!(file_system.metadata(&asset).unwrap().is_file());
    assert!(file_system.symlink_metadata(&asset).unwrap().is_file());
    assert_eq!(
        file_system.snapshot_file(&asset).as_deref(),
        Some("assets/logo.png")
    );
    assert_eq!(file_system.canonicalize(&asset).unwrap(), asset);
    fs::create_dir(source.join("assets")).unwrap();
    fs::write(&asset, "bytes absent from the manifest").unwrap();
    assert_eq!(
        file_system.read(&asset).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(
        file_system.read_to_string(&asset).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}

#[test]
fn manifest_rejects_escaping_paths_and_incorrect_materialization() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("wrong-size.ts"), "export default 42;").unwrap();
    for (entry, expected_gap) in [
        (
            ("../outside.ts", 0, false),
            "invalid snapshot manifest path",
        ),
        (("missing.ts", 0, true), "cannot inventory snapshot"),
        (
            ("wrong-size.ts", 0, true),
            "snapshot file does not match manifest type or size",
        ),
    ] {
        let manifest = write_manifest(directory.path(), &[entry]);
        let output = analyze_snapshot_with_manifest(&source, &manifest);
        assert!(
            output.gaps[0].reason.contains(expected_gap),
            "{:?}",
            output.gaps
        );
    }
}

#[cfg(unix)]
#[test]
fn manifest_rejects_a_materialized_file_under_a_symlink() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source");
    let outside = directory.path().join("outside");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("escaped.ts"), "").unwrap();
    std::os::unix::fs::symlink(outside, source.join("linked")).unwrap();
    let manifest = write_manifest(directory.path(), &[("linked/escaped.ts", 0, true)]);

    let output = analyze_snapshot_with_manifest(&source, &manifest);
    assert_eq!(
        output.gaps,
        [repository_gap(
            "snapshot directory is not a regular directory: linked".into()
        )]
    );
}

#[test]
fn manifest_ignores_excluded_directories_just_like_directory_walks() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source");
    fs::create_dir_all(source.join("src")).unwrap();
    fs::create_dir_all(source.join("node_modules/pkg")).unwrap();
    fs::create_dir_all(source.join(".hg")).unwrap();
    let main = "import value from './value';\n";
    let value = "export default 1;\n";
    let ignored_dep = "import './missing';\n";
    let ignored_cfg = "{not valid json";
    fs::write(source.join("src/main.ts"), main).unwrap();
    fs::write(source.join("src/value.ts"), value).unwrap();
    fs::write(source.join("node_modules/pkg/index.js"), ignored_dep).unwrap();
    fs::write(source.join("node_modules/pkg/tsconfig.json"), ignored_cfg).unwrap();
    fs::write(source.join(".hg/ignored.ts"), ignored_dep).unwrap();

    let walked = analyze_snapshot(&source);
    let manifest = write_manifest(
        directory.path(),
        &[
            ("src/main.ts", main.len() as u64, true),
            ("src/value.ts", value.len() as u64, true),
            ("node_modules/pkg/index.js", ignored_dep.len() as u64, true),
            (
                "node_modules/pkg/tsconfig.json",
                ignored_cfg.len() as u64,
                true,
            ),
            (".hg/ignored.ts", ignored_dep.len() as u64, true),
            (".svn/entries.py", 12, false),
        ],
    );
    let manifested = analyze_snapshot_with_manifest(&source, &manifest);
    assert_eq!(manifested, walked);
    assert_eq!(manifested.analyzed_files, ["src/main.ts", "src/value.ts"]);
    assert!(manifested.unsupported_files.is_empty());
    assert!(manifested.gaps.is_empty(), "{:?}", manifested.gaps);
}
