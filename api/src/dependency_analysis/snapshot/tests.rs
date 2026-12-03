use super::*;
use scope_domain::{
    content::SourceBlob,
    policy::ScopePath,
    repository::git::{GitPoolPackOwner, GitPoolPackStorage, GitSegmentRef},
};
use scope_storage::{EncryptedObjectStore, EncryptionKey, MemoryBackend, put_source_blob};
use std::sync::Arc;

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
    }
}

fn git_snapshot_file(path: &str) -> DependencySnapshotFile {
    let mut file = snapshot_file(path, 1, "100644");
    file.blob.content_ref = ContentRef::git_blob(file.blob.git_oid.clone());
    file
}

fn main_pack(plaintext_bytes: u64) -> GitPoolPack {
    GitPoolPack {
        id: "segment".to_string(),
        owner: GitPoolPackOwner::Main {
            first_sequence: 1,
            last_sequence: 1,
        },
        head_oid: "b".repeat(40),
        prerequisites: Vec::new(),
        storage: GitPoolPackStorage::Segment(GitSegmentRef {
            segment_id: "segment".to_string(),
            sha256: "c".repeat(64),
            plaintext_bytes,
            encoding_version: 2,
        }),
    }
}

#[test]
fn batch_parser_preserves_embedded_newlines_and_rejects_wrong_identity() {
    let oid = "a".repeat(40);
    let bytes = format!("{oid} blob 3\na\nb\n").into_bytes();
    let mut written = Vec::new();
    parse_git_blobs(&bytes, [(oid.as_str(), 3)], |oid, content| {
        written.push((oid.to_string(), content.to_vec()));
        Ok(())
    })
    .unwrap();
    assert_eq!(written, vec![(oid.clone(), b"a\nb".to_vec())]);

    let mut ignore = |_: &str, _: &[u8]| -> anyhow::Result<()> { Ok(()) };
    assert!(parse_git_blobs(b"wrong blob 3\na\nb\n", [(oid.as_str(), 3)], &mut ignore).is_err());
    assert!(parse_git_blobs(&bytes[..bytes.len() - 1], [(oid.as_str(), 3)], &mut ignore).is_err());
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
fn git_restore_is_bounded_only_when_an_analyzer_input_needs_a_git_blob() {
    let restore = |files: &[DependencySnapshotFile], packs: &[GitPoolPack]| {
        validate_git_restore(files, packs, GitRestoreBudget::RepositoryPacks)
    };
    let exact_count = vec![main_pack(1); MAX_GIT_MAIN_PACKS];
    assert!(restore(&[git_snapshot_file("src/main.ts")], &exact_count).unwrap());
    let over_count = vec![main_pack(1); MAX_GIT_MAIN_PACKS + 1];
    let count_error = restore(&[git_snapshot_file("src/main.ts")], &over_count).unwrap_err();
    assert!(
        count_error
            .chain()
            .all(|cause| !cause.is::<DeterministicSnapshotError>())
    );

    assert!(
        restore(
            &[git_snapshot_file("src/main.ts")],
            &[main_pack(MAX_GIT_PACK_BYTES)]
        )
        .unwrap()
    );
    let bytes_error = restore(
        &[git_snapshot_file("src/main.ts")],
        &[main_pack(MAX_GIT_PACK_BYTES + 1)],
    )
    .unwrap_err();
    assert!(
        bytes_error
            .chain()
            .all(|cause| !cause.is::<DeterministicSnapshotError>())
    );

    assert!(!restore(&[snapshot_file("src/main.ts", 1, "100644")], &over_count).unwrap());
    assert!(!restore(&[git_snapshot_file("assets/logo.png")], &over_count).unwrap());
}

#[test]
fn a_view_projection_restores_git_regardless_of_hidden_pack_volume() {
    let restore = |files: &[DependencySnapshotFile], packs: &[GitPoolPack]| {
        validate_git_restore(files, packs, GitRestoreBudget::VisibleFiles)
    };
    let hidden_volume = vec![main_pack(MAX_GIT_PACK_BYTES); MAX_GIT_MAIN_PACKS + 1];
    let visible = [git_snapshot_file("src/main.ts")];
    assert!(validate_files(&visible).is_ok());
    assert!(restore(&visible, &hidden_volume).unwrap());
    assert!(
        validate_git_restore(&visible, &hidden_volume, GitRestoreBudget::RepositoryPacks).is_err()
    );
    assert!(!restore(&[git_snapshot_file("assets/logo.png")], &hidden_volume).unwrap());
    assert!(!restore(&[snapshot_file("src/main.ts", 1, "100644")], &hidden_volume).unwrap());
}

#[tokio::test]
async fn blob_snapshot_stores_assets_in_the_manifest_and_cleans_up_readonly_files() {
    let objects = EncryptedObjectStore::new(
        Arc::new(MemoryBackend::default()),
        EncryptionKey::new("primary", [3; 32]).unwrap(),
    );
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
        (".github/workflows/nested/skip.yml", "jobs: {}\n", false),
        (".github/ci.yml", "jobs: {}\n", false),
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
    let mut files = Vec::new();
    for (path, content, _) in &fixtures {
        files.push(DependencySnapshotFile {
            path: ScopePath::parse(format!("/{path}")).unwrap(),
            blob: put_source_blob(&objects, content.as_bytes()).await.unwrap(),
        });
    }

    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source");
    let manifest = directory.path().join(SNAPSHOT_MANIFEST_FILE);
    fs::create_dir(&source).unwrap();
    let snapshot = Snapshot {
        directory,
        source,
        manifest,
    };
    let snapshot_root = snapshot.directory.path().to_path_buf();

    let cancellation = ProcessCancellation::new();
    let stored = write_files(
        &snapshot,
        &snapshot.directory.path().join("unused-git"),
        &files,
        &cancellation,
    )
    .unwrap();
    write_stored_files(&objects, stored, &cancellation)
        .await
        .unwrap();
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
        let path = snapshot.source.join(path);
        if materialized {
            assert_eq!(fs::read(&path).unwrap(), content.as_bytes(), "{path:?}");
        } else {
            assert!(!path.exists(), "{path:?}");
        }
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
    assert!(
        fs::metadata(snapshot.source.join("src/main.mts"))
            .unwrap()
            .permissions()
            .readonly()
    );

    drop(snapshot);
    assert!(!snapshot_root.exists());
}
