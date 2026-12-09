use super::*;
use scope_domain::{
    content::SourceBlob, content_ref::ContentRef, policy::ScopePath, views::ZoneId,
};

fn assert_deterministic(error: anyhow::Error) {
    assert!(error.is::<DeterministicSnapshotError>(), "{error:#}");
}

fn snapshot_file(path: &str, size_bytes: u64, git_file_mode: &str) -> DependencySnapshotFile {
    DependencySnapshotFile {
        path: ScopePath::parse(format!("/{path}")).unwrap(),
        blob: SourceBlob {
            content_ref: ContentRef::blob_sha256("a".repeat(64)),
            sha256: "a".repeat(64),
            git_oid: "b".repeat(40),
            git_file_mode: git_file_mode.to_string(),
            size_bytes,
        },
        native: None,
    }
}

fn native_file(path: &str, content: &str) -> DependencySnapshotFile {
    let mut file = snapshot_file(path, content.len() as u64, "100644");
    file.native = Some((
        ZoneId::parse("public").unwrap(),
        scope_vcs::blob_id(content.as_bytes()),
    ));
    file
}

fn empty_snapshot() -> Snapshot {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source");
    let manifest = directory.path().join(SNAPSHOT_MANIFEST_FILE);
    fs::create_dir(&source).unwrap();
    Snapshot {
        directory,
        source,
        manifest,
    }
}

#[test]
fn snapshot_validation_rejects_unsupported_modes_and_each_resource_limit() {
    for mode in ["040000", "160000"] {
        let unsupported_mode = snapshot_file("src/main.ts", 1, mode);
        assert_deterministic(validate_files(&[unsupported_mode]).unwrap_err());
    }
    let kept = files_without_symlinks(&[
        snapshot_file("src/link.ts", 12, SYMLINK_GIT_FILE_MODE),
        snapshot_file("src/main.ts", 1, "100644"),
    ]);
    assert_eq!(
        kept.iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        ["/src/main.ts"]
    );

    let too_many = vec![snapshot_file("asset.bin", 0, "100644"); MAX_FILES + 1];
    assert!(validate_files(&too_many[..MAX_FILES]).is_ok());
    assert_deterministic(validate_files(&too_many).unwrap_err());

    let oversized_file = snapshot_file("src/MAIN.TS", MAX_FILE_BYTES as u64 + 1, "100644");
    assert!(
        validate_files(&[snapshot_file(
            "src/main.ts",
            MAX_FILE_BYTES as u64,
            "100644"
        )])
        .is_ok()
    );
    assert_deterministic(validate_files(&[oversized_file]).unwrap_err());

    let total_limit_files = (0..=(MAX_SOURCE_BYTES / MAX_FILE_BYTES))
        .map(|index| snapshot_file(&format!("src/{index}.ts"), MAX_FILE_BYTES as u64, "100644"))
        .collect::<Vec<_>>();
    assert!(validate_files(&total_limit_files[..MAX_SOURCE_BYTES / MAX_FILE_BYTES]).is_ok());
    assert_deterministic(validate_files(&total_limit_files).unwrap_err());
}

#[test]
fn native_snapshot_records_every_file_in_the_manifest_and_cleans_up_readonly_files() {
    let fixtures = [
        (
            "tsconfig.json",
            r#"{"compilerOptions":{"baseUrl":"."}}"#,
            true,
        ),
        ("packages/app/package.json", "{}", true),
        ("src/main.mts", "import '../data.json';\n", true),
        ("data.json", r#"{"scope":true}"#, true),
        ("src/APP.TS", "import './Util.Mjs';\n", true),
        ("src/Util.Mjs", "import '../CONFIG.JSON';\n", true),
        ("CONFIG.JSON", r#"{"upper":true}"#, true),
        ("Settings.JsonC", r#"{"mixed":true}"#, true),
        (".github/workflows/ci.yml", "jobs: {}\n", true),
        (".github/workflows/nested/skip.yml", "jobs: {}\n", true),
        (".github/ci.yml", "jobs: {}\n", true),
        ("assets/LOGO.PNG", "not really a png", false),
        (
            "internal/private.rs",
            "pub const PRIVATE: bool = true;\n",
            true,
        ),
        (
            "internal/Cargo.toml",
            "[package]\nname = \"internal\"\n",
            true,
        ),
        (
            "internal/implementation.inc",
            "pub fn message() -> &'static str { include_str!(\"message.txt\") }\n",
            true,
        ),
        ("internal/generated.rs.in", "[1, 2, 3]\n", true),
        ("internal/message.txt", "hello\n", false),
        ("internal/private.py", "PRIVATE = True\n", true),
        ("Dockerfile", "COPY ./scripts/run.sh /run.sh\n", true),
        ("pnpm-lock.yaml", "lockfileVersion: '9.0'\n", false),
        ("assets/logo.png", "not really a png", false),
    ];
    let files = fixtures
        .iter()
        .map(|(path, content, _)| native_file(path, content))
        .collect::<Vec<_>>();
    let snapshot = empty_snapshot();
    let snapshot_root = snapshot.directory.path().to_path_buf();

    let natives = write_files(&snapshot, &files, &ProcessCancellation::new()).unwrap();
    assert!(!natives.is_empty());
    snapshot.freeze().unwrap();

    let manifest_path = snapshot_root.join(SNAPSHOT_MANIFEST_FILE);
    let manifest: SnapshotManifest =
        serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    assert_eq!(manifest.files.len(), fixtures.len());
    for (path, content, materialized) in fixtures {
        let entry = manifest
            .files
            .iter()
            .find(|entry| entry.path == path)
            .unwrap();
        assert_eq!(entry.size_bytes, content.len() as u64, "{path}");
        assert_eq!(entry.materialized, materialized, "{path}");
        assert!(!snapshot.source.join(path).exists(), "{path}");
    }
    assert!(
        fs::metadata(manifest_path)
            .unwrap()
            .permissions()
            .readonly()
    );
    assert!(
        fs::metadata(&snapshot.source)
            .unwrap()
            .permissions()
            .readonly()
    );

    drop(snapshot);
    assert!(!snapshot_root.exists());
}

#[test]
fn a_snapshot_file_without_a_native_object_is_a_deterministic_failure() {
    let snapshot = empty_snapshot();
    let files = [snapshot_file("src/main.ts", 1, "100644")];
    let Err(error) = write_files(&snapshot, &files, &ProcessCancellation::new()) else {
        panic!("a file without a native object must not be written");
    };
    assert_deterministic(error);
}
