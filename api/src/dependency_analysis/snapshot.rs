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
    dependency_analysis::is_snapshot_materialized_input,
    repository::{RepositoryIncarnation, git::GitPoolPack},
};
use scope_git_process::{ProcessCancellation, ProcessLimits, run_cancellable};
use scope_postgres::db::{DependencyAnalysisClaim, DependencySnapshotFile};
use scope_storage::{GitSegmentStore, ObjectStore, write_source_blob_to};
use scope_vcs::ObjectId;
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
const MAX_FILE_BYTES: usize = scope_domain::dependency_analysis::MAX_ANALYZER_FILE_BYTES as usize;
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
    fn create(scratch: &Path) -> anyhow::Result<Self> {
        fs::create_dir_all(scratch)?;
        let directory = tempfile::Builder::new()
            .prefix("snapshot-")
            .tempdir_in(scratch)?;
        let source = directory.path().join("source");
        let manifest = directory.path().join(SNAPSHOT_MANIFEST_FILE);
        fs::create_dir(&source)?;
        Ok(Self {
            directory,
            source,
            manifest,
        })
    }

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

pub(super) fn scratch_root(state: &AppState) -> PathBuf {
    state.data_dir.join("dependency-checks")
}

pub(super) async fn materialize(
    state: &AppState,
    claim: &DependencyAnalysisClaim,
    cancellation: ProcessCancellation,
) -> anyhow::Result<Snapshot> {
    materialize_view(state, claim, &claim.files, cancellation).await
}

pub(super) async fn materialize_view(
    state: &AppState,
    claim: &DependencyAnalysisClaim,
    visible: &[DependencySnapshotFile],
    cancellation: ProcessCancellation,
) -> anyhow::Result<Snapshot> {
    let source = (&claim.incarnation, claim.main_packs.as_slice());
    let native = NativeSource::Published;
    materialize_files(state, source, native, visible, cancellation).await
}

pub(super) async fn materialize_native(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    merged: &BTreeMap<ObjectId, Vec<u8>>,
    files: &[DependencySnapshotFile],
    cancellation: ProcessCancellation,
) -> anyhow::Result<Snapshot> {
    let native = NativeSource::Request(merged);
    materialize_files(state, (incarnation, &[]), native, files, cancellation).await
}

async fn materialize_files(
    state: &AppState,
    (incarnation, main_packs): (&RepositoryIncarnation, &[GitPoolPack]),
    native: NativeSource<'_>,
    files: &[DependencySnapshotFile],
    cancellation: ProcessCancellation,
) -> anyhow::Result<Snapshot> {
    check_cancellation(&cancellation)?;
    let files = files_without_symlinks(files);
    validate_files(&files)?;
    let snapshot = Snapshot::create(&scratch_root(state))?;
    let bare = snapshot.directory.path().join("git");
    if validate_git_restore(&files, main_packs)? {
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
        for pack in main_packs {
            restore_pack(
                &state.git_segment_store,
                incarnation,
                pack,
                &bare,
                deadline,
                &cancellation,
            )
            .await?;
        }
    }
    let blocking_cancellation = cancellation.clone();
    let (snapshot, (stored, natives)) = tokio::task::spawn_blocking(move || {
        let written = write_files(&snapshot, &bare, &files, &blocking_cancellation)?;
        anyhow::Ok((snapshot, written))
    })
    .await??;
    write_stored_files(state.object_store.as_ref(), stored, &cancellation).await?;
    natives
        .write(state, incarnation, native, &cancellation)
        .await?;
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
    let to_err = |error: crate::error::ApiError| anyhow::anyhow!(error.into_operator_diagnostic());
    let budget = remaining_git_time(deadline)?;
    let fetched = tokio::select! {
        fetched = fetch_pack(store, incarnation, pack) => fetched.map_err(to_err)?,
        () = cancellation.cancelled() => anyhow::bail!("dependency snapshot was canceled"),
        () = tokio::time::sleep(budget) => anyhow::bail!("dependency snapshot Git restoration timed out"),
    };
    let budget = remaining_git_time(deadline)?;
    install_fetched(bare.to_path_buf(), fetched, budget, cancellation)
        .await
        .map_err(to_err)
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
        is_snapshot_materialized_input(file.path.as_str(), file.blob.size_bytes)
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
    validate_entries(files.iter().map(|file| SnapshotEntryFacts {
        path: file.path.as_str().trim_start_matches('/'),
        git_file_mode: &file.blob.git_file_mode,
        size_bytes: file.blob.size_bytes,
    }))
}

struct SnapshotEntryFacts<'a> {
    path: &'a str,
    git_file_mode: &'a str,
    size_bytes: u64,
}

fn validate_entries<'a>(
    entries: impl ExactSizeIterator<Item = SnapshotEntryFacts<'a>>,
) -> anyhow::Result<()> {
    if entries.len() > MAX_FILES {
        return Err(deterministic_failure(format!(
            "dependency snapshot exceeds {MAX_FILES} files"
        )));
    }
    let mut bytes = 0_u64;
    for entry in entries {
        if !is_supported_git_file_mode(entry.git_file_mode) {
            return Err(deterministic_failure(
                "dependency snapshot contains an unsupported file mode",
            ));
        }
        let path = entry.path;
        if !is_snapshot_manifest_path(path) {
            return Err(deterministic_failure(format!(
                "invalid dependency snapshot path: {path:?}"
            )));
        }
        if is_snapshot_materialized_input(path, entry.size_bytes) {
            if entry.size_bytes > MAX_FILE_BYTES as u64 {
                return Err(deterministic_failure(format!(
                    "dependency source file exceeds {MAX_FILE_BYTES} bytes"
                )));
            }
            bytes = bytes.saturating_add(entry.size_bytes);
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
) -> anyhow::Result<(Vec<(PathBuf, SourceBlob)>, NativeTargets)> {
    let mut git_targets: BTreeMap<String, GitBlobTarget> = BTreeMap::new();
    let mut stored = Vec::new();
    let mut natives = NativeTargets::default();
    let mut manifest = SnapshotManifest {
        files: Vec::with_capacity(files.len()),
    };
    for file in files {
        check_cancellation(cancellation)?;
        let relative_path = file.path.as_str().trim_start_matches('/');
        let materialized = is_snapshot_materialized_input(relative_path, file.blob.size_bytes);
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
        if let Some(native) = &file.native {
            natives.add(native, file.blob.size_bytes, path)?;
            continue;
        }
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
    Ok((stored, natives))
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

mod commit;
mod native;
mod view_merge;
pub(super) use commit::materialize_tree;
use native::{NativeSource, NativeTargets};
pub(super) use view_merge::{combined_object_repo, merge_view_request_tree};

#[cfg(test)]
mod restore_tests;

#[cfg(test)]
mod tests;
