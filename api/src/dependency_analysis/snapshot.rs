use crate::{
    git::pool_install::{fetch_pack, install_fetched},
    state::AppState,
};
use scope_dependency_analyzer::{
    SNAPSHOT_MANIFEST_FILE, SnapshotManifest, SnapshotManifestEntry, is_snapshot_manifest_path,
    write_snapshot_manifest,
};
use scope_domain::{
    content::{SYMLINK_GIT_FILE_MODE, SourceBlob, is_supported_git_file_mode},
    content_ref::ContentRef,
    dependency_analysis::is_analyzer_input,
    repository::{RepositoryIncarnation, git::GitPoolPack},
};
use scope_git_process::{ProcessCancellation, ProcessLimits, run_cancellable};
use scope_postgres::db::{DependencyAnalysisClaim, DependencySnapshotFile};
use scope_storage::{GitSegmentStore, ObjectStore, write_source_blob_to};
use std::{
    collections::BTreeMap,
    fmt, fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use tempfile::TempDir;

const MAX_FILES: usize = 20_000;
const MAX_SOURCE_BYTES: usize = 64 * 1024 * 1024;
const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;
const MAX_GIT_MAIN_PACKS: usize = 128;
const MAX_GIT_PACK_BYTES: u64 = 256 * 1024 * 1024;
const GIT_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug)]
pub(super) struct DeterministicSnapshotError(pub(super) String);

impl fmt::Display for DeterministicSnapshotError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for DeterministicSnapshotError {}

fn deterministic_failure(reason: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(DeterministicSnapshotError(reason.into()))
}

pub(super) struct Snapshot {
    directory: TempDir,
    pub(super) source: PathBuf,
    pub(super) manifest: PathBuf,
}

impl Snapshot {
    fn freeze(&self) -> std::io::Result<()> {
        freeze_tree(&self.source)?;
        freeze_tree(&self.manifest)
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        if let Err(error) = set_tree_writable(self.directory.path()) {
            tracing::warn!(%error, "failed to make the dependency snapshot removable");
        }
    }
}

pub(super) async fn materialize(
    state: &AppState,
    claim: &DependencyAnalysisClaim,
    cancellation: ProcessCancellation,
) -> anyhow::Result<Snapshot> {
    check_cancellation(&cancellation)?;
    let files = files_without_symlinks(&claim.files);
    validate_files(&files)?;
    let scratch = state.data_dir.join("dependency-checks");
    fs::create_dir_all(&scratch)?;
    let directory = tempfile::Builder::new()
        .prefix("snapshot-")
        .tempdir_in(scratch)?;
    let source = directory.path().join("source");
    let manifest = directory.path().join(SNAPSHOT_MANIFEST_FILE);
    fs::create_dir(&source)?;
    let snapshot = Snapshot {
        directory,
        source,
        manifest,
    };
    let bare = snapshot.directory.path().join("git");
    if validate_git_restore(&files, &claim.main_packs)? {
        let deadline = Instant::now() + GIT_TIMEOUT;
        let init_bare = bare.clone();
        let init_cancellation = cancellation.clone();
        let init_timeout = remaining_git_time(deadline)?;
        tokio::task::spawn_blocking(move || {
            git(
                None,
                &[
                    "init",
                    "--bare",
                    "--template=",
                    &init_bare.to_string_lossy(),
                ],
                None,
                64 * 1024,
                init_timeout,
                &init_cancellation,
            )
        })
        .await??;
        for pack in &claim.main_packs {
            restore_pack(
                &state.git_segment_store,
                &claim.incarnation,
                pack,
                &bare,
                deadline,
                &cancellation,
            )
            .await?;
        }
    }
    let blocking_cancellation = cancellation.clone();
    let (snapshot, stored) = tokio::task::spawn_blocking(move || {
        let stored = write_files(&snapshot, &bare, &files, &blocking_cancellation)?;
        anyhow::Ok((snapshot, stored))
    })
    .await??;
    write_stored_files(state.object_store.as_ref(), stored, &cancellation).await?;
    tokio::task::spawn_blocking(move || {
        snapshot.freeze()?;
        Ok(snapshot)
    })
    .await?
}

async fn restore_pack(
    store: &GitSegmentStore,
    incarnation: &RepositoryIncarnation,
    pack: &GitPoolPack,
    bare: &Path,
    deadline: Instant,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<()> {
    check_cancellation(cancellation)?;
    let fetch_budget = remaining_git_time(deadline)?;
    let fetched = tokio::select! {
        fetched = fetch_pack(store, incarnation, pack) => {
            fetched.map_err(|error| anyhow::anyhow!(error.into_operator_diagnostic()))?
        }
        () = cancellation.cancelled() => anyhow::bail!("dependency snapshot was canceled"),
        () = tokio::time::sleep(fetch_budget) => {
            anyhow::bail!("dependency snapshot Git restoration timed out")
        }
    };
    install_fetched(
        bare.to_path_buf(),
        fetched,
        remaining_git_time(deadline)?,
        cancellation,
    )
    .await
    .map_err(|error| anyhow::anyhow!(error.into_operator_diagnostic()))
}

async fn write_stored_files(
    objects: &dyn ObjectStore,
    stored: Vec<(PathBuf, SourceBlob)>,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<()> {
    for (path, blob) in stored {
        check_cancellation(cancellation)?;
        let mut file = tokio::fs::File::create(&path).await?;
        write_source_blob_to(objects, &blob, &mut file).await?;
    }
    Ok(())
}

fn check_cancellation(cancellation: &ProcessCancellation) -> anyhow::Result<()> {
    if cancellation.is_cancelled() {
        anyhow::bail!("dependency snapshot was canceled");
    }
    Ok(())
}

fn validate_git_restore(
    files: &[DependencySnapshotFile],
    packs: &[GitPoolPack],
) -> anyhow::Result<bool> {
    let required = files.iter().any(|file| {
        is_analyzer_input(file.path.as_str())
            && matches!(&file.blob.content_ref, ContentRef::GitBlob { .. })
    });
    if !required {
        return Ok(false);
    }
    if packs.len() > MAX_GIT_MAIN_PACKS {
        anyhow::bail!("dependency snapshot exceeds {MAX_GIT_MAIN_PACKS} Git main packs");
    }
    let bytes = packs.iter().try_fold(0_u64, |total, pack| {
        total.checked_add(pack.storage.stored_bytes())
    });
    if bytes.is_none_or(|bytes| bytes > MAX_GIT_PACK_BYTES) {
        anyhow::bail!("dependency snapshot exceeds {MAX_GIT_PACK_BYTES} Git pack bytes");
    }
    Ok(true)
}

fn remaining_git_time(deadline: Instant) -> anyhow::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|remaining| !remaining.is_zero())
        .ok_or_else(|| anyhow::anyhow!("dependency snapshot Git restoration timed out"))
}

fn files_without_symlinks(files: &[DependencySnapshotFile]) -> Vec<DependencySnapshotFile> {
    files
        .iter()
        .filter(|file| file.blob.git_file_mode != SYMLINK_GIT_FILE_MODE)
        .cloned()
        .collect()
}

fn validate_files(files: &[DependencySnapshotFile]) -> anyhow::Result<()> {
    if files.len() > MAX_FILES {
        return Err(deterministic_failure(format!(
            "dependency snapshot exceeds {MAX_FILES} files"
        )));
    }
    let mut bytes = 0_u64;
    for file in files {
        if !is_supported_git_file_mode(&file.blob.git_file_mode) {
            return Err(deterministic_failure(
                "dependency snapshot contains an unsupported file mode",
            ));
        }
        let path = file.path.as_str().trim_start_matches('/');
        if !is_snapshot_manifest_path(path) {
            return Err(deterministic_failure(format!(
                "invalid dependency snapshot path: {path:?}"
            )));
        }
        if is_analyzer_input(path) {
            if file.blob.size_bytes > MAX_FILE_BYTES as u64 {
                return Err(deterministic_failure(format!(
                    "dependency source file exceeds {MAX_FILE_BYTES} bytes"
                )));
            }
            bytes = bytes.saturating_add(file.blob.size_bytes);
        }
    }
    if bytes > MAX_SOURCE_BYTES as u64 {
        return Err(deterministic_failure(format!(
            "dependency snapshot exceeds {MAX_SOURCE_BYTES} source bytes"
        )));
    }
    Ok(())
}

fn write_files(
    snapshot: &Snapshot,
    bare: &Path,
    files: &[DependencySnapshotFile],
    cancellation: &ProcessCancellation,
) -> anyhow::Result<Vec<(PathBuf, SourceBlob)>> {
    let mut git_targets: BTreeMap<String, GitBlobTarget> = BTreeMap::new();
    let mut stored = Vec::new();
    let mut manifest = SnapshotManifest {
        files: Vec::with_capacity(files.len()),
    };
    for file in files {
        check_cancellation(cancellation)?;
        let relative_path = file.path.as_str().trim_start_matches('/');
        let materialized = is_analyzer_input(relative_path);
        manifest.files.push(SnapshotManifestEntry {
            path: relative_path.to_owned(),
            size_bytes: file.blob.size_bytes,
            materialized,
        });
        if !materialized {
            continue;
        }
        let path = snapshot.source.join(relative_path);
        let parent = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("snapshot file has no parent"))?;
        fs::create_dir_all(parent)?;
        match &file.blob.content_ref {
            ContentRef::GitBlob { git_oid } => {
                if git_oid != &file.blob.git_oid {
                    anyhow::bail!("dependency source blob identity does not match its Git OID");
                }
                let target = git_targets
                    .entry(git_oid.clone())
                    .or_insert_with(|| GitBlobTarget {
                        size_bytes: file.blob.size_bytes,
                        paths: Vec::new(),
                    });
                if target.size_bytes != file.blob.size_bytes {
                    anyhow::bail!("dependency source blob size does not match metadata");
                }
                target.paths.push(path);
            }
            ContentRef::BlobSha256(_) | ContentRef::GitBundleSha256(_) => {
                stored.push((path, file.blob.clone()));
            }
        }
    }
    write_git_blobs(bare, &git_targets, cancellation)?;
    write_snapshot_manifest(&snapshot.manifest, &manifest)?;
    Ok(stored)
}

struct GitBlobTarget {
    size_bytes: u64,
    paths: Vec<PathBuf>,
}

fn write_git_blobs(
    bare: &Path,
    targets: &BTreeMap<String, GitBlobTarget>,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<()> {
    if targets.is_empty() {
        return Ok(());
    }
    for oid in targets.keys() {
        if oid.len() != 40 || !oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            anyhow::bail!("dependency source has an invalid Git OID");
        }
    }
    let input = targets
        .keys()
        .map(|oid| format!("{oid}\n"))
        .collect::<String>()
        .into_bytes();
    let output = git(
        Some(bare),
        &["cat-file", "--batch"],
        Some(input),
        MAX_SOURCE_BYTES + MAX_FILES * 100,
        GIT_TIMEOUT,
        cancellation,
    )?;
    let expected = targets
        .iter()
        .map(|(oid, target)| (oid.as_str(), target.size_bytes));
    parse_git_blobs(&output, expected, |oid, content| {
        check_cancellation(cancellation)?;
        for path in &targets[oid].paths {
            fs::write(path, content)?;
        }
        Ok(())
    })
}

fn parse_git_blobs<'a>(
    output: &[u8],
    expected: impl IntoIterator<Item = (&'a str, u64)>,
    mut write: impl FnMut(&str, &[u8]) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let mut remaining = output;
    for (oid, size) in expected {
        let header_end = remaining
            .iter()
            .position(|byte| *byte == b'\n')
            .ok_or_else(|| anyhow::anyhow!("Git blob batch response has no header"))?;
        let header = std::str::from_utf8(&remaining[..header_end])?;
        if header != format!("{oid} blob {size}") {
            anyhow::bail!("Git blob batch response does not match source metadata");
        }
        remaining = &remaining[header_end + 1..];
        let size = usize::try_from(size)?;
        if remaining.get(size) != Some(&b'\n') {
            anyhow::bail!("Git blob batch response is truncated");
        }
        write(oid, &remaining[..size])?;
        remaining = &remaining[size + 1..];
    }
    if !remaining.is_empty() {
        anyhow::bail!("unexpected trailing Git batch content");
    }
    Ok(())
}

fn git(
    repo: Option<&Path>,
    args: &[&str],
    input: Option<Vec<u8>>,
    limit: usize,
    timeout: Duration,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<Vec<u8>> {
    let mut command = Command::new("git");
    command.arg("-c").arg("core.hooksPath=/dev/null");
    if let Some(repo) = repo {
        command.arg("--git-dir").arg(repo);
    }
    command.args(args);
    let output = run_cancellable(
        &mut command,
        input,
        ProcessLimits::new(timeout).with_max_stdout_bytes(limit),
        "materializing dependency snapshot",
        cancellation,
    )?;
    if !output.status.success() {
        anyhow::bail!(
            "dependency snapshot Git operation failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(output.stdout)
}

fn freeze_tree(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        for entry in fs::read_dir(path)? {
            freeze_tree(&entry?.path())?;
        }
    }
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_readonly(true);
    fs::set_permissions(path, permissions)
}

fn set_tree_writable(path: &Path) -> std::io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        permissions.set_mode(if path.is_dir() { 0o700 } else { 0o600 });
    }
    #[cfg(not(unix))]
    permissions.set_readonly(false);
    fs::set_permissions(path, permissions)?;
    if path.is_dir() {
        for entry in fs::read_dir(path)? {
            set_tree_writable(&entry?.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod restore_tests;

#[cfg(test)]
mod tests {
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
        assert!(
            parse_git_blobs(b"wrong blob 3\na\nb\n", [(oid.as_str(), 3)], &mut ignore).is_err()
        );
        assert!(
            parse_git_blobs(&bytes[..bytes.len() - 1], [(oid.as_str(), 3)], &mut ignore).is_err()
        );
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
        let exact_count = vec![main_pack(1); MAX_GIT_MAIN_PACKS];
        assert!(validate_git_restore(&[git_snapshot_file("src/main.ts")], &exact_count).unwrap());
        let over_count = vec![main_pack(1); MAX_GIT_MAIN_PACKS + 1];
        let count_error =
            validate_git_restore(&[git_snapshot_file("src/main.ts")], &over_count).unwrap_err();
        assert!(
            count_error
                .chain()
                .all(|cause| !cause.is::<DeterministicSnapshotError>())
        );

        assert!(
            validate_git_restore(
                &[git_snapshot_file("src/main.ts")],
                &[main_pack(MAX_GIT_PACK_BYTES)]
            )
            .unwrap()
        );
        let bytes_error = validate_git_restore(
            &[git_snapshot_file("src/main.ts")],
            &[main_pack(MAX_GIT_PACK_BYTES + 1)],
        )
        .unwrap_err();
        assert!(
            bytes_error
                .chain()
                .all(|cause| !cause.is::<DeterministicSnapshotError>())
        );

        assert!(
            !validate_git_restore(&[snapshot_file("src/main.ts", 1, "100644")], &over_count)
                .unwrap()
        );
        assert!(
            !validate_git_restore(&[git_snapshot_file("assets/logo.png")], &over_count).unwrap()
        );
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
            ("assets/LOGO.PNG", "not really a png", false),
            (
                "internal/private.rs",
                "pub const PRIVATE: bool = true;\n",
                false,
            ),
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
}
