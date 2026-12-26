use super::{
    fsio::{detect_mode, is_temp_name, mtime_nanos, read_content},
    marker::CachedFile,
    paths::{scope_path, workspace_file},
};
use anyhow::Context;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use scope_domain::{policy::ScopePath, repo_control::is_request_protected_path, views::ZoneId};
use scope_vcs::{FileMode, MARKER_FILE, ObjectId, blob_id};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Content {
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
        Ok(metadata) if !metadata.is_file() && !metadata.file_type().is_symlink() => {
            anyhow::bail!(
                "{} is a special file and cannot be tracked by Scope; remove or replace it first",
                file.display()
            );
        }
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
        if mtime == cached.mtime_nanos && metadata.len() == cached.size_bytes {
            return Ok(Freshness::Clean);
        }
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
pub(crate) enum ChangeKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct LocalChange {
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
    scan_with(root, cached, added_zone, false)
}

pub(super) fn verified_scan(
    root: &Path,
    cached: &[CachedFile],
    added_zone: &dyn Fn(&ScopePath) -> ZoneId,
) -> anyhow::Result<ScanResult> {
    scan_with(root, cached, added_zone, true)
}

fn scan_with(
    root: &Path,
    cached: &[CachedFile],
    added_zone: &dyn Fn(&ScopePath) -> ZoneId,
    verify_content: bool,
) -> anyhow::Result<ScanResult> {
    let mut result = ScanResult::default();
    let mut on_disk = BTreeSet::new();
    let mut rules = Vec::new();
    rules.extend(ignore_rules(root, &root.join(".git/info/exclude"))?);
    walk(root, root, &mut rules, &mut on_disk)?;
    let index = cached
        .iter()
        .map(|file| (&file.path, file))
        .collect::<BTreeMap<_, _>>();
    for file in cached {
        result.scanned_files += 1;
        let state = if verify_content {
            verified_freshness(root, file)?
        } else {
            freshness(root, file)?
        };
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

fn ignore_rules(dir: &Path, file: &Path) -> anyhow::Result<Option<Gitignore>> {
    match fs::symlink_metadata(file) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Ok(None),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error).with_context(|| format!("inspect {}", file.display())),
    }
    let bytes = fs::read(file).with_context(|| format!("read {}", file.display()))?;
    let mut builder = GitignoreBuilder::new(dir);
    for line in String::from_utf8_lossy(&bytes).lines() {
        builder.add_line(Some(file.to_path_buf()), line).ok();
    }
    let rules = builder
        .build()
        .with_context(|| format!("parse {}", file.display()))?;
    Ok((!rules.is_empty()).then_some(rules))
}

fn ignored(rules: &[Gitignore], path: &Path, is_dir: bool) -> bool {
    rules
        .iter()
        .rev()
        .map(|rules| rules.matched(path, is_dir))
        .find(|matched| !matched.is_none())
        .is_some_and(|matched| matched.is_ignore())
}

fn walk(
    root: &Path,
    dir: &Path,
    rules: &mut Vec<Gitignore>,
    found: &mut BTreeSet<ScopePath>,
) -> anyhow::Result<()> {
    let local = ignore_rules(dir, &dir.join(".gitignore"))?;
    let pushed = local.is_some();
    rules.extend(local);
    let entries = fs::read_dir(dir).with_context(|| format!("read {}", dir.display()))?;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        let name = entry.file_name();
        if (dir == root && name == MARKER_FILE)
            || name == ".git"
            || is_temp_name(&name)
            || ignored(rules, &path, file_type.is_dir())
        {
            continue;
        }
        if file_type.is_dir() {
            if is_nested_workspace(&path)? {
                continue;
            }
            walk(root, &path, rules, found)?;
        } else if !file_type.is_file() && !file_type.is_symlink() {
            continue;
        } else if let Some(scope) = scope_path(root, &path) {
            found.insert(scope);
        } else {
            anyhow::bail!("{} is not a valid Scope path", path.display());
        }
    }
    if pushed {
        rules.pop();
    }
    Ok(())
}

fn is_nested_workspace(dir: &Path) -> anyhow::Result<bool> {
    let marker = dir.join(MARKER_FILE);
    match fs::symlink_metadata(&marker) {
        Ok(_) => Ok(true),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error).with_context(|| format!("inspect {}", marker.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::{ChangeKind, freshness, verified_scan};
    use crate::native_vcs::{fsio::mtime_nanos, marker::CachedFile};
    use scope_domain::{policy::ScopePath, views::ZoneId};
    use scope_vcs::{FileMode, blob_id};
    use std::fs;

    #[test]
    fn verified_scan_detects_same_length_same_mtime_tracked_edits() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tracked.txt");
        fs::write(&file, b"alpha").unwrap();
        let metadata = fs::symlink_metadata(&file).unwrap();
        let cached = CachedFile {
            path: ScopePath::parse("/tracked.txt").unwrap(),
            mtime_nanos: mtime_nanos(&metadata),
            size_bytes: metadata.len(),
            object_id: blob_id(b"omega"),
            zone: ZoneId::parse("public").unwrap(),
            mode: FileMode::Regular,
        };
        let scanned =
            verified_scan(dir.path(), &[cached], &|_| ZoneId::parse("public").unwrap()).unwrap();
        assert_eq!(scanned.changes.len(), 1);
        assert_eq!(scanned.changes[0].status, ChangeKind::Modified);
        assert_eq!(
            scanned.changes[0].content.unwrap().object_id,
            blob_id(b"alpha")
        );
    }

    #[cfg(unix)]
    #[test]
    fn tracked_file_replaced_by_special_file_is_rejected_without_reading() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("tracked.txt");
        let _listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let cached = CachedFile {
            path: ScopePath::parse("/tracked.txt").unwrap(),
            mtime_nanos: 0,
            size_bytes: 5,
            object_id: blob_id(b"hello"),
            zone: ZoneId::parse("public").unwrap(),
            mode: FileMode::Regular,
        };
        let error = freshness(dir.path(), &cached).unwrap_err().to_string();
        assert!(error.contains("special file"), "{error}");
    }
}
