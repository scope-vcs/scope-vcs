use super::{
    fsio::{create_symlink, detect_mode, mtime_nanos, read_content, set_mode, temp_sibling},
    marker::CachedFile,
    paths::{PreflightPath, preflight_workspace_file, scope_path, workspace_file},
    scan::{Freshness, verified_freshness},
    store::NativeStore,
};
use crate::error::CliError;
use anyhow::Context;
use scope_domain::policy::ScopePath;
use scope_vcs::{FileMode, UnionEntry, blob_id};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Debug, Default, Serialize)]
pub(super) struct MaterializeReport {
    pub written: Vec<ScopePath>,
    pub removed: Vec<ScopePath>,
    pub unchanged: usize,
    #[serde(skip)]
    pub files: Vec<CachedFile>,
}

enum Step<'a> {
    Keep(&'a UnionEntry, &'a CachedFile),
    Adopt(CachedFile),
    Write(&'a UnionEntry),
    Remove(&'a CachedFile),
}

pub(super) fn materialize(
    root: &Path,
    store: &NativeStore,
    previous: &[CachedFile],
    target: &[UnionEntry],
) -> anyhow::Result<MaterializeReport> {
    let mut case_insensitive = None;
    if let Some((first, second)) = find_case_collision(target) {
        let insensitive = is_case_insensitive_fs(root)?;
        case_insensitive = Some(insensitive);
        if insensitive {
            return Err(CliError::conflict(format!(
                "filesystem at {} cannot materialize case-colliding paths {first} and {second}",
                root.display()
            ))
            .into());
        }
    }
    let old = previous
        .iter()
        .map(|file| (&file.path, file))
        .collect::<BTreeMap<_, _>>();
    let wanted = target
        .iter()
        .map(|entry| (entry.path(), entry))
        .collect::<BTreeMap<_, _>>();
    let mut steps = Vec::new();
    let mut conflicts = Vec::new();
    let mut removable = BTreeSet::new();
    for (path, file) in &old {
        if !wanted.contains_key(path) {
            let state = verified_freshness(root, file)?;
            if !matches!(state, Freshness::Missing) && !state.is_clean() {
                conflicts.push(path.to_string());
            } else {
                removable.insert(*path);
            }
            steps.push(Step::Remove(file));
        }
    }
    let case_insensitive = if removable.is_empty() {
        false
    } else if let Some(insensitive) = case_insensitive {
        insensitive
    } else {
        is_case_insensitive_fs(root)?
    };
    let removed_folded = if case_insensitive {
        removable
            .iter()
            .map(|path| path.as_str().to_lowercase())
            .collect::<BTreeSet<_>>()
    } else {
        BTreeSet::new()
    };
    for (path, entry) in &wanted {
        match old.get(path) {
            Some(file)
                if entry.entry.object_id == file.object_id && entry.entry.mode == file.mode =>
            {
                steps.push(Step::Keep(entry, file));
            }
            Some(file) if verified_freshness(root, file)?.is_clean() => {
                steps.push(Step::Write(entry))
            }
            _ => {
                let destination = match preflight_workspace_file(root, path, &removable)? {
                    PreflightPath::BlockedByRemovedSymlink => {
                        steps.push(Step::Write(entry));
                        continue;
                    }
                    PreflightPath::Ready(destination) => destination,
                };
                if aliases_removed_path(path, &removed_folded) {
                    steps.push(Step::Write(entry));
                    continue;
                }
                if let Some(adopted) = converged(&destination, entry)? {
                    steps.push(Step::Adopt(adopted));
                    continue;
                }
                let replaceable = !old.contains_key(path)
                    && match fs::symlink_metadata(&destination) {
                        Ok(metadata) if metadata.is_dir() => {
                            only_removed_files(root, &destination, &removable)?
                        }
                        Ok(_) => false,
                        Err(error) if error.kind() == io::ErrorKind::NotFound => true,
                        Err(error) if error.kind() == io::ErrorKind::NotADirectory => {
                            blocked_by_removed_file(root, &destination, &removable)?
                        }
                        Err(error) => {
                            return Err(error)
                                .with_context(|| format!("inspect {}", destination.display()));
                        }
                    };
                if !replaceable {
                    conflicts.push(path.to_string());
                }
                steps.push(Step::Write(entry));
            }
        }
    }
    if !conflicts.is_empty() {
        return Err(CliError::conflict(format!(
            "local edits would be overwritten in {}; push or revert them, then retry",
            conflicts.join(", ")
        ))
        .into());
    }
    let mut report = MaterializeReport::default();
    for step in steps {
        match step {
            Step::Keep(entry, file) => {
                report.unchanged += 1;
                report.files.push(CachedFile {
                    zone: entry.zone.clone(),
                    ..file.clone()
                });
            }
            Step::Adopt(file) => {
                report.unchanged += 1;
                report.files.push(file);
            }
            Step::Write(entry) => {
                report.files.push(write_entry(root, store, entry)?);
                report.written.push(entry.path().clone());
            }
            Step::Remove(file) => {
                remove_file(root, &file.path)?;
                report.removed.push(file.path.clone());
            }
        }
    }
    report
        .files
        .sort_by(|left, right| left.path.cmp(&right.path));
    Ok(report)
}

fn converged(destination: &Path, entry: &UnionEntry) -> anyhow::Result<Option<CachedFile>> {
    let metadata = match fs::symlink_metadata(destination) {
        Ok(metadata) if metadata.is_file() || metadata.file_type().is_symlink() => metadata,
        Ok(_) => return Ok(None),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(error) => {
            return Err(error).with_context(|| format!("inspect {}", destination.display()));
        }
    };
    let mode = detect_mode(&metadata, Some(entry.entry.mode));
    if mode != entry.entry.mode
        || blob_id(&read_content(destination, mode)?) != entry.entry.object_id
    {
        return Ok(None);
    }
    Ok(Some(cached(entry, &metadata)))
}

fn cached(entry: &UnionEntry, metadata: &fs::Metadata) -> CachedFile {
    CachedFile {
        path: entry.path().clone(),
        mtime_nanos: mtime_nanos(metadata),
        size_bytes: metadata.len(),
        object_id: entry.entry.object_id,
        zone: entry.zone.clone(),
        mode: entry.entry.mode,
    }
}

fn only_removed_files(
    root: &Path,
    dir: &Path,
    removable: &BTreeSet<&ScopePath>,
) -> anyhow::Result<bool> {
    let mut found = false;
    for entry in fs::read_dir(dir).with_context(|| format!("read {}", dir.display()))? {
        let entry = entry?;
        let child = entry.path();
        found = true;
        let clean = if entry.file_type()?.is_dir() {
            only_removed_files(root, &child, removable)?
        } else {
            scope_path(root, &child).is_some_and(|path| removable.contains(&path))
        };
        if !clean {
            return Ok(false);
        }
    }
    Ok(found)
}

fn blocked_by_removed_file(
    root: &Path,
    destination: &Path,
    removable: &BTreeSet<&ScopePath>,
) -> anyhow::Result<bool> {
    for ancestor in destination.ancestors().skip(1) {
        if ancestor == root || !ancestor.starts_with(root) {
            break;
        }
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if metadata.is_dir() => return Ok(false),
            Ok(_) => {
                return Ok(scope_path(root, ancestor).is_some_and(|path| removable.contains(&path)));
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) => {}
            Err(error) => {
                return Err(error).with_context(|| format!("inspect {}", ancestor.display()));
            }
        }
    }
    Ok(false)
}

fn write_entry(root: &Path, store: &NativeStore, entry: &UnionEntry) -> anyhow::Result<CachedFile> {
    let destination = workspace_file(root, entry.path())?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    if entry.entry.mode == FileMode::Symlink {
        let target = store.read_object(&entry.entry.object_id)?;
        let temp = temp_sibling(&destination)?;
        let linked = create_symlink(&target, &temp).and_then(|()| fs::rename(&temp, &destination));
        if linked.is_err() {
            fs::remove_file(&temp).ok();
        }
        linked.with_context(|| format!("create symlink {}", destination.display()))?;
    } else {
        let bytes = store.read_object(&entry.entry.object_id)?;
        let temp = temp_sibling(&destination)?;
        let copied = fs::write(&temp, &bytes)
            .and_then(|()| set_mode(&temp, entry.entry.mode))
            .and_then(|()| fs::rename(&temp, &destination));
        if copied.is_err() {
            fs::remove_file(&temp).ok();
        }
        copied.with_context(|| format!("write {}", destination.display()))?;
    }
    let metadata = fs::symlink_metadata(&destination)?;
    Ok(cached(entry, &metadata))
}

fn remove_existing(path: &Path) -> anyhow::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => return Ok(()),
        Ok(_) => {}
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(());
        }
        Err(error) => return Err(error).with_context(|| format!("inspect {}", path.display())),
    }
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(())
        }
        Err(error) => Err(error).with_context(|| format!("remove {}", path.display())),
    }
}

fn remove_file(root: &Path, path: &ScopePath) -> anyhow::Result<()> {
    let file = workspace_file(root, path)?;
    remove_existing(&file)?;
    let mut parent: Option<PathBuf> = file.parent().map(Path::to_path_buf);
    while let Some(dir) = parent {
        if dir == root || fs::remove_dir(&dir).is_err() {
            break;
        }
        parent = dir.parent().map(Path::to_path_buf);
    }
    Ok(())
}

fn aliases_removed_path(path: &ScopePath, removed_folded: &BTreeSet<String>) -> bool {
    !removed_folded.is_empty() && removed_folded.contains(&path.as_str().to_lowercase())
}

fn find_case_collision(target: &[UnionEntry]) -> Option<(ScopePath, ScopePath)> {
    let mut folded = target
        .iter()
        .map(|entry| (entry.path().as_str().to_lowercase(), entry.path()))
        .collect::<Vec<_>>();
    folded.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(right.1)));
    for pair in folded.windows(2) {
        let (left_key, left_path) = &pair[0];
        let (right_key, right_path) = &pair[1];
        if left_key == right_key
            || right_key
                .strip_prefix(left_key.as_str())
                .is_some_and(|tail| tail.starts_with('/'))
        {
            return Some(((*left_path).clone(), (*right_path).clone()));
        }
    }
    None
}

fn is_case_insensitive_fs(root: &Path) -> anyhow::Result<bool> {
    let mut nonce = [0_u8; 8];
    getrandom::fill(&mut nonce)
        .map_err(|error| anyhow::anyhow!("generate case probe name: {error}"))?;
    let hex = hex::encode(nonce);
    let lower = root.join(format!(".scope-vcs-case-{hex}-a.tmp"));
    let upper = root.join(format!(".scope-vcs-case-{hex}-A.tmp"));
    fs::write(&lower, b"")
        .with_context(|| format!("probe case sensitivity in {}", root.display()))?;
    let insensitive = fs::symlink_metadata(&upper).is_ok();
    fs::remove_file(&lower).ok();
    Ok(insensitive)
}

#[cfg(test)]
mod tests {
    use super::{aliases_removed_path, converged, find_case_collision};
    use scope_domain::{policy::ScopePath, views::ZoneId};
    use scope_vcs::{FileMode, UnionEntry, ZoneEntry, blob_id};
    use std::collections::BTreeSet;

    fn entry(path: &str) -> UnionEntry {
        UnionEntry {
            zone: ZoneId::parse("public").unwrap(),
            entry: ZoneEntry {
                path: ScopePath::parse(path).unwrap(),
                mode: FileMode::Regular,
                object_id: blob_id(b"x"),
                size_bytes: 1,
            },
        }
    }

    #[test]
    fn case_collision_detects_exact_and_file_directory_aliases_without_false_positives() {
        let exact = [entry("/Foo.txt"), entry("/foo.txt")];
        assert!(find_case_collision(&exact).is_some());

        let file_vs_dir = [entry("/dir"), entry("/Dir/nested.txt")];
        assert!(find_case_collision(&file_vs_dir).is_some());

        let distinct = [entry("/Dir/a.txt"), entry("/dir/b.txt")];
        assert!(find_case_collision(&distinct).is_none());
    }

    #[test]
    fn removed_case_alias_matches_case_only_renames_and_ignores_unrelated_paths() {
        let removed = BTreeSet::from(["/foo.txt".to_string()]);
        assert!(aliases_removed_path(
            &ScopePath::parse("/Foo.txt").unwrap(),
            &removed
        ));
        assert!(!aliases_removed_path(
            &ScopePath::parse("/bar.txt").unwrap(),
            &removed
        ));
        assert!(!aliases_removed_path(
            &ScopePath::parse("/Foo.txt").unwrap(),
            &BTreeSet::new()
        ));
    }

    #[cfg(unix)]
    #[test]
    fn converged_skips_unix_sockets_without_reading_them() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("pipe.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        assert!(converged(&sock, &entry("/pipe.sock")).unwrap().is_none());
    }
}
