use super::{
    fsio::{create_symlink, detect_mode, mtime_nanos, read_content, set_mode, temp_sibling},
    marker::{AppliedFiles, CachedFile, WorkspaceMarker},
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
    Write(&'a UnionEntry, Option<&'a CachedFile>),
    Remove(&'a CachedFile),
}

pub(super) fn materialize(
    root: &Path,
    store: &NativeStore,
    previous: &[CachedFile],
    target: &[UnionEntry],
) -> anyhow::Result<MaterializeReport> {
    apply(root, store, plan(root, previous, target)?)
}

pub(super) fn refresh(
    root: &Path,
    store: &NativeStore,
    previous: &[CachedFile],
    target: &[UnionEntry],
    checkpoint: impl FnOnce() -> WorkspaceMarker,
) -> anyhow::Result<MaterializeReport> {
    let steps = plan(root, previous, target)?;
    let applying = applied_files(&steps);
    if !applying.is_empty() {
        checkpoint().record_plan(root, applying)?;
    }
    apply(root, store, steps)
}

fn applied_files(steps: &[Step<'_>]) -> AppliedFiles {
    steps
        .iter()
        .filter_map(|step| match step {
            Step::Write(entry, _) => Some((
                entry.path().clone(),
                Some(CachedFile {
                    path: entry.path().clone(),
                    mtime_nanos: 0,
                    size_bytes: entry.entry.size_bytes,
                    object_id: entry.entry.object_id,
                    zone: entry.zone.clone(),
                    mode: entry.entry.mode,
                }),
            )),
            Step::Remove(file) => Some((file.path.clone(), None)),
            Step::Keep(..) | Step::Adopt(_) => None,
        })
        .collect()
}

fn plan<'a>(
    root: &Path,
    previous: &'a [CachedFile],
    target: &'a [UnionEntry],
) -> anyhow::Result<Vec<Step<'a>>> {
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
                steps.push(Step::Write(entry, Some(file)))
            }
            _ => {
                let destination = match preflight_workspace_file(root, path, &removable)? {
                    PreflightPath::BlockedByRemovedSymlink => {
                        steps.push(Step::Write(entry, None));
                        continue;
                    }
                    PreflightPath::Ready(destination) => destination,
                };
                if aliases_removed_path(path, &removed_folded) {
                    steps.push(Step::Write(entry, None));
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
                steps.push(Step::Write(entry, None));
            }
        }
    }
    if !conflicts.is_empty() {
        return Err(local_edits(&conflicts.join(", ")));
    }
    Ok(steps)
}

fn local_edits(paths: &str) -> anyhow::Error {
    CliError::conflict(format!(
        "local edits would be overwritten in {paths}; save your edits elsewhere, restore the affected paths from a clean checkout of the same view, retry, then reapply your edits"
    ))
    .into()
}

fn apply(
    root: &Path,
    store: &NativeStore,
    steps: Vec<Step<'_>>,
) -> anyhow::Result<MaterializeReport> {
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
            Step::Write(entry, replaced) => {
                report
                    .files
                    .push(write_entry(root, store, entry, replaced)?);
                report.written.push(entry.path().clone());
            }
            Step::Remove(file) => {
                let state = verified_freshness(root, file)?;
                if !matches!(state, Freshness::Missing) && !state.is_clean() {
                    return Err(local_edits(file.path.as_str()));
                }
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

fn require_unedited(
    root: &Path,
    entry: &UnionEntry,
    replaced: Option<&CachedFile>,
) -> anyhow::Result<()> {
    let unedited = match replaced {
        Some(file) => verified_freshness(root, file)?.is_clean(),
        None => match fs::symlink_metadata(workspace_file(root, entry.path())?) {
            Ok(_) => false,
            Err(error) if error.kind() == io::ErrorKind::NotFound => true,
            Err(error) => {
                return Err(error).with_context(|| format!("inspect {}", entry.path()));
            }
        },
    };
    if unedited {
        Ok(())
    } else {
        Err(local_edits(entry.path().as_str()))
    }
}

fn write_entry(
    root: &Path,
    store: &NativeStore,
    entry: &UnionEntry,
    replaced: Option<&CachedFile>,
) -> anyhow::Result<CachedFile> {
    let destination = workspace_file(root, entry.path())?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let bytes = store.read_object(&entry.entry.object_id)?;
    let temp = temp_sibling(&destination)?;
    let staged = if entry.entry.mode == FileMode::Symlink {
        create_symlink(&bytes, &temp)
    } else {
        fs::write(&temp, &bytes).and_then(|()| set_mode(&temp, entry.entry.mode))
    };
    let written = staged
        .with_context(|| format!("write {}", destination.display()))
        .and_then(|()| require_unedited(root, entry, replaced))
        .and_then(|()| {
            fs::rename(&temp, &destination)
                .with_context(|| format!("write {}", destination.display()))
        });
    if written.is_err() {
        fs::remove_file(&temp).ok();
    }
    written?;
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

pub(super) fn recovery_aliases(
    root: &Path,
    applying: &AppliedFiles,
) -> anyhow::Result<BTreeSet<ScopePath>> {
    let removed = applying
        .iter()
        .filter(|(_, file)| file.is_none())
        .map(|(path, _)| (path.as_str().to_lowercase(), path))
        .collect::<BTreeMap<_, _>>();
    let mut aliases = BTreeSet::new();
    if !applying.keys().any(|path| {
        removed
            .get(&path.as_str().to_lowercase())
            .is_some_and(|old| *old != path)
    }) || !is_case_insensitive_fs(root)?
    {
        return Ok(aliases);
    }
    for (path, file) in applying {
        if file.is_none() {
            continue;
        }
        let Some(old) = removed.get(&path.as_str().to_lowercase()) else {
            continue;
        };
        let present = exact_spelling(root, path)?;
        aliases.insert(if present {
            (*old).clone()
        } else {
            path.clone()
        });
    }
    Ok(aliases)
}

fn exact_spelling(root: &Path, path: &ScopePath) -> anyhow::Result<bool> {
    let destination = workspace_file(root, path)?;
    let mut dir = root.to_owned();
    for part in destination.strip_prefix(root)?.iter() {
        let mut found = false;
        for entry in fs::read_dir(&dir)? {
            if entry?.file_name() == part {
                found = true;
                break;
            }
        }
        if !found {
            return Ok(false);
        }
        dir.push(part);
    }
    Ok(true)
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
    use super::{aliases_removed_path, apply, converged, find_case_collision, materialize, plan};
    use crate::native_vcs::store::NativeStore;
    use scope_domain::{policy::ScopePath, views::ZoneId};
    use scope_vcs::{FileMode, UnionEntry, ZoneEntry, blob_id};
    use std::{collections::BTreeSet, fs};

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

    #[test]
    fn recovering_a_case_only_rename_checks_the_spelling_of_the_whole_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("Docs")).unwrap();
        fs::write(root.join("Docs/a"), b"x").unwrap();
        let matches =
            |path: &str| super::exact_spelling(root, &ScopePath::parse(path).unwrap()).unwrap();
        assert!(matches("/Docs/a"));
        assert!(!matches("/docs/a"));
        assert!(!matches("/Docs/A"));
        fs::rename(root.join("Docs"), root.join("intermediate")).unwrap();
        fs::rename(root.join("intermediate"), root.join("docs")).unwrap();
        assert!(matches("/docs/a"));
        assert!(!matches("/Docs/a"));
    }

    #[cfg(unix)]
    #[test]
    fn converged_skips_unix_sockets_without_reading_them() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("pipe.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        assert!(converged(&sock, &entry("/pipe.sock")).unwrap().is_none());
    }

    #[test]
    fn edits_saved_after_the_conflict_check_are_kept() {
        let base = tempfile::tempdir().unwrap();
        let store = NativeStore::open(base.path(), "https://scope.test", "o/r", None).unwrap();
        let version = |path: &str, bytes: &[u8]| {
            store.put_object(&blob_id(bytes), bytes).unwrap();
            let mut entry = entry(path);
            entry.entry.object_id = blob_id(bytes);
            entry
        };
        let old = [version("/changed", b"old"), version("/removed", b"old")];
        let next = [version("/added", b"new"), version("/changed", b"new")];
        for edited in ["added", "changed", "removed"] {
            let work = tempfile::tempdir().unwrap();
            let previous = materialize(work.path(), &store, &[], &old).unwrap().files;
            let steps = plan(work.path(), &previous, &next).unwrap();
            fs::write(work.path().join(edited), "mine").unwrap();
            assert!(apply(work.path(), &store, steps).is_err(), "{edited}");
            assert_eq!(fs::read(work.path().join(edited)).unwrap(), b"mine");
        }
    }
}
