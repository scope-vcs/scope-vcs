use super::*;
use scope_domain::dependency_analysis::{DependencyEdge, DependencyEdgeKind};
use std::fs;

fn edge(source_path: impl Into<String>, target_path: impl Into<String>) -> DependencyEdge {
    DependencyEdge {
        source_path: source_path.into(),
        target_path: target_path.into(),
        kind: DependencyEdgeKind::Import,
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

#[test]
fn only_an_oversized_extended_settings_file_leaves_a_repository_gap() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source");
    fs::create_dir(&source).unwrap();
    let app = "import '@int/c';\n";
    fs::write(source.join("app.ts"), app).unwrap();
    let settings_gap = repository_gap(OVERSIZED_SETTINGS_GAP.into());
    for (extended, size_bytes, refused) in [
        ("base.json", limits::MAX_SOURCE_BYTES + 1, true),
        ("tsconfig.base", 70, false),
        ("base.json5", 70, false),
        ("package-lock.json", 70, false),
    ] {
        let config = format!(r#"{{"extends":"./{extended}"}}"#);
        fs::write(source.join("tsconfig.json"), &config).unwrap();
        let files = [
            ("app.ts", app.len() as u64, true),
            (extended, size_bytes, false),
            ("tsconfig.json", config.len() as u64, true),
        ];
        let manifest = write_manifest(directory.path(), &files);

        let gaps = analyze_snapshot_with_manifest(&source, &manifest).gaps;

        assert_eq!(
            gaps.contains(&settings_gap),
            refused,
            "{extended}: {gaps:?}"
        );
        assert!(gaps.iter().any(|gap| gap.path == "tsconfig.json") != refused);
    }
}
