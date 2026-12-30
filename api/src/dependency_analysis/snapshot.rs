use crate::{state::AppState, vcs::load_dependency_objects};
use scope_dependency_analyzer::{
    SNAPSHOT_MANIFEST_FILE, SnapshotManifest, SnapshotManifestEntry,
    file_memory::{
        KNOWN_FINDINGS_FILE, SOURCE_CONTENTS_FILE, SourceContent, can_be_left_out, file_id,
        remembered_files,
    },
    is_root_source, is_snapshot_manifest_path, write_snapshot_manifest,
};
use scope_domain::{
    content::{SYMLINK_GIT_FILE_MODE, is_supported_git_file_mode},
    dependency_analysis::is_snapshot_materialized_input,
    repository::RepositoryIncarnation,
    views::ZoneId,
};
use scope_git_process::ProcessCancellation;
use scope_postgres::db::DependencySnapshotFile;
use scope_vcs::ObjectId;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use tempfile::TempDir;

const MAX_FILES: usize = 20_000;
const MAX_SOURCE_BYTES: usize = 64 * 1024 * 1024;
const MAX_FILE_BYTES: usize = scope_domain::dependency_analysis::MAX_ANALYZER_FILE_BYTES as usize;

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
    pub(super) file_memory: Option<PathBuf>,
    pub(super) leaves_files_out: bool,
    written: BTreeMap<ObjectId, PathBuf>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SnapshotInputs {
    All,
    RootSources,
}

impl SnapshotInputs {
    fn include(self, path: &str, size_bytes: u64) -> bool {
        is_snapshot_materialized_input(path, size_bytes)
            && (self == Self::All || is_root_source(path))
    }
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
            file_memory: None,
            leaves_files_out: false,
            written: BTreeMap::new(),
        })
    }

    fn freeze(&self) -> std::io::Result<()> {
        freeze_tree(&self.source)?;
        freeze_tree(&self.manifest)
    }
}

fn lend_file_memory(
    snapshot: &mut Snapshot,
    sources: &[SourceContent],
    known: Option<&[u8]>,
) -> anyhow::Result<()> {
    let directory = snapshot.directory.path().join("file-memory");
    fs::create_dir(&directory)?;
    fs::write(
        directory.join(SOURCE_CONTENTS_FILE),
        serde_json::to_vec(sources)?,
    )?;
    if let Some(known) = known {
        fs::write(directory.join(KNOWN_FINDINGS_FILE), known)?;
    }
    snapshot.leaves_files_out = sources.iter().any(|source| source.left_out);
    snapshot.file_memory = Some(directory);
    Ok(())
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
    incarnation: &RepositoryIncarnation,
    contents: Contents<'_>,
    (files, inputs): (&[DependencySnapshotFile], SnapshotInputs),
    known: Option<Arc<Vec<u8>>>,
    cancellation: ProcessCancellation,
) -> anyhow::Result<Snapshot> {
    check_cancellation(&cancellation)?;
    let files = files_without_symlinks(files);
    validate_files(&files)?;
    let mut snapshot = Snapshot::create(&scratch_root(state))?;
    let blocking_cancellation = cancellation.clone();
    let (mut snapshot, natives) = tokio::task::spawn_blocking(move || {
        let known = known.as_deref().map(Vec::as_slice);
        let natives = write_files(&mut snapshot, &files, inputs, known, &blocking_cancellation)?;
        anyhow::Ok((snapshot, natives))
    })
    .await??;
    snapshot.written = natives
        .write(state, incarnation, contents, &cancellation)
        .await?;
    tokio::task::spawn_blocking(move || {
        snapshot.freeze()?;
        Ok(snapshot)
    })
    .await?
}

fn check_cancellation(cancellation: &ProcessCancellation) -> anyhow::Result<()> {
    if cancellation.is_cancelled() {
        anyhow::bail!("dependency snapshot was canceled");
    }
    Ok(())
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
    snapshot: &mut Snapshot,
    files: &[DependencySnapshotFile],
    inputs: SnapshotInputs,
    known: Option<&[u8]>,
    cancellation: &ProcessCancellation,
) -> anyhow::Result<NativeTargets> {
    let remembered = known.map(remembered_files).unwrap_or_default();
    let mut sources = Vec::new();
    let mut natives = NativeTargets::default();
    let mut manifest = SnapshotManifest {
        files: Vec::with_capacity(files.len()),
    };
    for file in files {
        check_cancellation(cancellation)?;
        let relative_path = file.path.as_str().trim_start_matches('/');
        let mut materialized = inputs.include(relative_path, file.blob.size_bytes);
        if materialized
            && can_be_left_out(relative_path)
            && let Some((_, id)) = &file.native
        {
            let left_out = remembered.contains(&file_id(relative_path, id.as_bytes()));
            materialized = !left_out;
            sources.push(SourceContent {
                path: relative_path.to_owned(),
                content: *id.as_bytes(),
                left_out,
            });
        }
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
        let native = file.native.as_ref().ok_or_else(|| {
            deterministic_failure("dependency snapshot file has no native Scope VCS object")
        })?;
        natives.add(native, file.blob.size_bytes, path)?;
    }
    write_snapshot_manifest(&snapshot.manifest, &manifest)?;
    if inputs == SnapshotInputs::All {
        lend_file_memory(snapshot, &sources, known)?;
    }
    Ok(natives)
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

pub(super) type Contents<'a> = (NativeSource<'a>, Option<&'a Snapshot>);

#[derive(Clone, Copy)]
pub(super) enum NativeSource<'a> {
    Published,
    Request(&'a BTreeMap<ObjectId, Vec<u8>>),
}

#[derive(Default)]
pub(in crate::dependency_analysis) struct NativeTargets {
    zones: BTreeSet<ZoneId>,
    objects: BTreeMap<ObjectId, (u64, Vec<PathBuf>)>,
}

impl NativeTargets {
    fn add(
        &mut self,
        (zone, id): &(ZoneId, ObjectId),
        size_bytes: u64,
        path: PathBuf,
    ) -> anyhow::Result<()> {
        self.zones.insert(zone.clone());
        let (expected, paths) = self
            .objects
            .entry(*id)
            .or_insert_with(|| (size_bytes, Vec::new()));
        if *expected != size_bytes {
            anyhow::bail!("dependency source object size does not match metadata");
        }
        paths.push(path);
        Ok(())
    }

    async fn write(
        self,
        state: &AppState,
        incarnation: &RepositoryIncarnation,
        (source, written): Contents<'_>,
        cancellation: &ProcessCancellation,
    ) -> anyhow::Result<BTreeMap<ObjectId, PathBuf>> {
        let empty = BTreeMap::new();
        let (published_only, merged) = match source {
            NativeSource::Published => (true, &empty),
            NativeSource::Request(merged) => (false, merged),
        };
        let written = |id: &ObjectId| written.and_then(|snapshot| snapshot.written.get(id));
        let ids = self
            .objects
            .keys()
            .filter(|id| !merged.contains_key(id) && written(id).is_none())
            .copied()
            .collect::<Vec<_>>();
        let mut loaded = if ids.is_empty() {
            BTreeMap::new()
        } else {
            check_cancellation(cancellation)?;
            let zones = self.zones.into_iter().collect::<Vec<_>>();
            let load = load_dependency_objects(
                state,
                incarnation,
                (&zones, published_only),
                &ids,
                MAX_SOURCE_BYTES as u64,
            );
            tokio::select! {
                loaded = load => loaded.map_err(|error| anyhow::anyhow!(error.into_operator_diagnostic()))?,
                () = cancellation.cancelled() => anyhow::bail!("dependency snapshot was canceled"),
            }
        };
        let mut objects = Vec::with_capacity(self.objects.len());
        for (id, (size_bytes, paths)) in self.objects {
            let bytes = merged.get(&id).cloned().or_else(|| loaded.remove(&id));
            let content = match (bytes, written(&id)) {
                (Some(bytes), _) if bytes.len() as u64 == size_bytes => Content::Loaded(bytes),
                (None, Some(path)) => Content::Written(path.clone()),
                _ => {
                    return Err(match source {
                        NativeSource::Published => {
                            anyhow::anyhow!("dependency snapshot native object is unavailable")
                        }
                        NativeSource::Request(_) => deterministic_failure(
                            "dependency snapshot request object is unavailable",
                        ),
                    });
                }
            };
            objects.push((id, content, paths));
        }
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || {
            let mut written = BTreeMap::new();
            for (id, content, paths) in objects {
                for path in &paths {
                    check_cancellation(&cancellation)?;
                    match &content {
                        Content::Loaded(bytes) => fs::write(path, bytes)?,
                        Content::Written(source) => fs::hard_link(source, path)?,
                    }
                }
                written.extend(paths.into_iter().next().map(|path| (id, path)));
            }
            Ok(written)
        })
        .await?
    }
}

enum Content {
    Loaded(Vec<u8>),
    Written(PathBuf),
}
