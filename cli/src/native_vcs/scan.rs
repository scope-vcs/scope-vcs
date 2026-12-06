use super::{
    fsio::{detect_mode, mtime_nanos, read_content},
    marker::CachedFile,
    paths::{MARKER_FILE, scope_path, workspace_file},
};
use anyhow::Context;
use scope_domain::{policy::ScopePath, repo_control::is_request_protected_path, views::ZoneId};
use scope_vcs::{FileMode, ObjectId, chunking::blob_id};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Content {
    pub object_id: ObjectId,
    pub size_bytes: u64,
    pub mode: FileMode,
}

#[derive(Debug)]
pub(super) enum Freshness {
    Clean,
    Restat(CachedFile),
    Modified(Content),
    Missing,
}

impl Freshness {
    pub(super) fn is_clean(&self) -> bool {
        matches!(self, Self::Clean | Self::Restat(_))
    }
}

pub(super) fn freshness(root: &Path, cached: &CachedFile) -> anyhow::Result<Freshness> {
    inspect_freshness(root, cached, false)
}

pub(super) fn verified_freshness(root: &Path, cached: &CachedFile) -> anyhow::Result<Freshness> {
    inspect_freshness(root, cached, true)
}

fn inspect_freshness(
    root: &Path,
    cached: &CachedFile,
    verify_content: bool,
) -> anyhow::Result<Freshness> {
    let file = workspace_file(root, &cached.path)?;
    let metadata = match fs::symlink_metadata(&file) {
        Ok(metadata) if metadata.is_dir() => return Ok(Freshness::Missing),
        Ok(metadata) => metadata,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(Freshness::Missing);
        }
        Err(error) => return Err(error).with_context(|| format!("inspect {}", file.display())),
    };
    let mode = detect_mode(&metadata, Some(cached.mode));
    let mtime = mtime_nanos(&metadata);
    if !verify_content
        && mtime == cached.mtime_nanos
        && metadata.len() == cached.size_bytes
        && mode == cached.mode
    {
        return Ok(Freshness::Clean);
    }
    let bytes = read_content(&file, mode)?;
    let object_id = blob_id(&bytes);
    if object_id == cached.object_id && mode == cached.mode {
        return Ok(Freshness::Restat(CachedFile {
            mtime_nanos: mtime,
            size_bytes: metadata.len(),
            ..cached.clone()
        }));
    }
    Ok(Freshness::Modified(Content {
        object_id,
        size_bytes: bytes.len() as u64,
        mode,
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LocalChange {
    pub path: ScopePath,
    pub status: ChangeKind,
    pub zone: ZoneId,
    pub protected: bool,
    #[serde(skip)]
    pub content: Option<Content>,
}

#[derive(Debug, Default)]
pub(super) struct ScanResult {
    pub changes: Vec<LocalChange>,
    pub refreshed: Vec<CachedFile>,
    pub scanned_files: usize,
    pub hashed_files: usize,
}

pub(super) fn scan(
    root: &Path,
    cached: &[CachedFile],
    added_zone: &dyn Fn(&ScopePath) -> ZoneId,
) -> anyhow::Result<ScanResult> {
    let mut result = ScanResult::default();
    let mut on_disk = BTreeSet::new();
    walk(root, root, &mut on_disk)?;
    let index = cached
        .iter()
        .map(|file| (&file.path, file))
        .collect::<BTreeMap<_, _>>();
    for file in cached {
        result.scanned_files += 1;
        let state = freshness(root, file)?;
        if !matches!(state, Freshness::Clean | Freshness::Missing) {
            result.hashed_files += 1;
        }
        let (status, content) = match state {
            Freshness::Clean => continue,
            Freshness::Restat(refreshed) => {
                result.refreshed.push(refreshed);
                continue;
            }
            Freshness::Modified(content) => (ChangeKind::Modified, Some(content)),
            Freshness::Missing => (ChangeKind::Deleted, None),
        };
        result.changes.push(change(
            file.path.clone(),
            status,
            file.zone.clone(),
            content,
        ));
    }
    for path in on_disk.iter().filter(|path| !index.contains_key(path)) {
        result.scanned_files += 1;
        result.hashed_files += 1;
        let file = workspace_file(root, path)?;
        let metadata = fs::symlink_metadata(&file)?;
        let mode = detect_mode(&metadata, None);
        let bytes = read_content(&file, mode)?;
        let content = Content {
            object_id: blob_id(&bytes),
            size_bytes: bytes.len() as u64,
            mode,
        };
        let zone = added_zone(path);
        result
            .changes
            .push(change(path.clone(), ChangeKind::Added, zone, Some(content)));
    }
    result
        .changes
        .sort_by(|left, right| left.path.cmp(&right.path));
    Ok(result)
}

fn change(
    path: ScopePath,
    status: ChangeKind,
    zone: ZoneId,
    content: Option<Content>,
) -> LocalChange {
    LocalChange {
        protected: is_request_protected_path(&path),
        path,
        status,
        zone,
        content,
    }
}

fn walk(root: &Path, dir: &Path, found: &mut BTreeSet<ScopePath>) -> anyhow::Result<()> {
    let entries = fs::read_dir(dir).with_context(|| format!("read {}", dir.display()))?;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        let name = entry.file_name();
        if (dir == root && name == MARKER_FILE) || name == ".git" {
            continue;
        }
        if file_type.is_dir() {
            walk(root, &path, found)?;
        } else if let Some(scope) = scope_path(root, &path) {
            found.insert(scope);
        } else {
            anyhow::bail!("{} is not a valid Scope path", path.display());
        }
    }
    Ok(())
}
