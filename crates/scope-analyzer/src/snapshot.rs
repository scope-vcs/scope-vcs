use crate::{model::AnalysisGap, paths};
use scope_dependency_analyzer::{
    IGNORED_DIRECTORY_NAMES, SnapshotManifest, SnapshotManifestEntry, file_memory::LeftOut,
    is_in_ignored_directory, is_snapshot_manifest_path,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufReader, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) const MAX_FILES: usize = 100_000;
pub(crate) const MAX_SOURCE_BYTES: u64 = scope_domain::dependency_analysis::MAX_ANALYZER_FILE_BYTES;
const MAX_MANIFEST_BYTES: u64 = 256 * 1024 * 1024;
const CARGO_BUILD_DIRECTORY: &str = "target";
const CARGO_MANIFEST: &str = "Cargo.toml";
const CACHE_DIRECTORY_TAG: &str = "CACHEDIR.TAG";

#[derive(Clone, Copy, Debug)]
pub(crate) struct SnapshotFile {
    pub(crate) size_bytes: u64,
    pub(crate) materialized: bool,
}

#[derive(Debug)]
pub(crate) struct Snapshot {
    root: PathBuf,
    files: BTreeMap<String, SnapshotFile>,
    directories: BTreeSet<String>,
    gaps: Vec<AnalysisGap>,
    left_out: Arc<LeftOut>,
}

impl Snapshot {
    pub(crate) fn open(root: &Path, manifest: Option<&Path>) -> Result<Self, String> {
        let root = fs::canonicalize(root)
            .map_err(|error| format!("cannot read snapshot directory: {error}"))?;
        if !root.is_dir() {
            return Err("snapshot path is not a directory".into());
        }
        let mut snapshot = Self {
            root,
            files: BTreeMap::new(),
            directories: BTreeSet::from([String::new()]),
            gaps: Vec::new(),
            left_out: Arc::default(),
        };
        match manifest {
            Some(manifest) => snapshot.load_manifest(&read_manifest(manifest)?)?,
            None => snapshot.walk()?,
        }
        Ok(snapshot)
    }

    pub(crate) fn leave_out(&mut self, left_out: &Arc<LeftOut>) {
        self.left_out = left_out.clone();
    }

    pub(crate) fn take_gaps(&mut self) -> Vec<AnalysisGap> {
        std::mem::take(&mut self.gaps)
    }

    pub(crate) fn file(&self, path: &str) -> Option<SnapshotFile> {
        self.files.get(path).copied()
    }

    pub(crate) fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }

    pub(crate) fn contains_file(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }

    pub(crate) fn files_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.files
            .keys()
            .map(String::as_str)
            .filter(move |path| paths::file_name(path) == name)
    }

    pub(crate) fn files_in<'a>(&'a self, directory: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.files
            .keys()
            .map(String::as_str)
            .filter(move |path| paths::parent_directory(path) == directory)
    }

    pub(crate) fn subdirectories<'a>(
        &'a self,
        directory: &'a str,
    ) -> impl Iterator<Item = &'a str> + 'a {
        self.directories
            .iter()
            .map(String::as_str)
            .filter(move |path| !path.is_empty() && paths::parent_directory(path) == directory)
    }

    pub(crate) fn read(&self, path: &str) -> Result<String, String> {
        self.left_out.note_if_needed(path);
        let file = self
            .file(path)
            .ok_or_else(|| "file is not present in the snapshot".to_owned())?;
        if file.size_bytes > MAX_SOURCE_BYTES {
            return Err("file is over 4 MB, so it was not checked".into());
        }
        if !file.materialized {
            return Err("file is not materialized in the snapshot".into());
        }
        let absolute = self.contained_path(path)?;
        let file = open_without_following(&absolute).map_err(read_error)?;
        let metadata = file.metadata().map_err(read_error)?;
        if !metadata.is_file() || metadata.len() > MAX_SOURCE_BYTES {
            return Err("snapshot file is not a regular file within the size limit".into());
        }
        let mut bytes = Vec::new();
        file.take(MAX_SOURCE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(read_error)?;
        if bytes.len() as u64 > MAX_SOURCE_BYTES {
            return Err("snapshot file is not a regular file within the size limit".into());
        }
        String::from_utf8(bytes).map_err(|_| "file is not valid UTF-8".to_owned())
    }

    fn contained_path(&self, path: &str) -> Result<PathBuf, String> {
        let mut absolute = self.root.clone();
        let mut segments = path.split('/').peekable();
        while let Some(segment) = segments.next() {
            if matches!(segment, "" | "." | "..") {
                return Err("snapshot path is not a normalized relative path".into());
            }
            absolute.push(segment);
            if segments.peek().is_some() {
                let metadata = fs::symlink_metadata(&absolute).map_err(read_error)?;
                if !metadata.is_dir() {
                    return Err(
                        "snapshot file has an ancestor that is not a regular directory".into(),
                    );
                }
            }
        }
        Ok(absolute)
    }

    fn insert(&mut self, path: String, file: SnapshotFile) -> Result<(), String> {
        if self.files.len() >= MAX_FILES {
            return Err(format!("snapshot file limit exceeded ({MAX_FILES})"));
        }
        let mut directory = paths::parent_directory(&path);
        while !directory.is_empty() && self.directories.insert(directory.to_owned()) {
            directory = paths::parent_directory(directory);
        }
        if self.directories.contains(&path) || self.files.insert(path.clone(), file).is_some() {
            return Err(format!("conflicting snapshot path: {path}"));
        }
        Ok(())
    }

    fn load_manifest(&mut self, manifest: &SnapshotManifest) -> Result<(), String> {
        let mut checked = BTreeSet::new();
        for SnapshotManifestEntry {
            path,
            size_bytes,
            materialized,
        } in &manifest.files
        {
            if !is_snapshot_manifest_path(path) {
                return Err(format!("invalid snapshot manifest path: {path:?}"));
            }
            if is_in_ignored_directory(path) {
                continue;
            }
            if *materialized {
                self.check_materialized(path, *size_bytes, &mut checked)?;
            }
            self.insert(
                path.clone(),
                SnapshotFile {
                    size_bytes: *size_bytes,
                    materialized: *materialized,
                },
            )?;
        }
        Ok(())
    }

    fn check_materialized(
        &self,
        path: &str,
        size_bytes: u64,
        checked: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        for (index, _) in path.match_indices('/') {
            let directory = &path[..index];
            if checked.insert(directory.to_owned()) {
                let metadata =
                    fs::symlink_metadata(self.root.join(directory)).map_err(inventory_error)?;
                if !metadata.is_dir() {
                    return Err(format!(
                        "snapshot directory is not a regular directory: {directory}"
                    ));
                }
            }
        }
        let metadata = fs::symlink_metadata(self.root.join(path)).map_err(inventory_error)?;
        if !metadata.is_file() || metadata.len() != size_bytes {
            return Err(format!(
                "snapshot file does not match manifest type or size: {path}"
            ));
        }
        Ok(())
    }

    fn walk(&mut self) -> Result<(), String> {
        let mut pending = vec![(self.root.clone(), String::new())];
        while let Some((absolute, parent)) = pending.pop() {
            let mut entries = fs::read_dir(&absolute)
                .and_then(|entries| entries.collect::<Result<Vec<_>, _>>())
                .map_err(inventory_error)?;
            entries.sort_by_key(fs::DirEntry::file_name);
            for entry in entries {
                let Some(name) = entry.file_name().to_str().map(ToOwned::to_owned) else {
                    self.gaps.push(AnalysisGap::new(
                        parent.clone(),
                        "A file name that is not valid UTF-8 was skipped by the analyzer.",
                    ));
                    continue;
                };
                let path = if parent.is_empty() {
                    name.clone()
                } else {
                    format!("{parent}/{name}")
                };
                let file_type = entry.file_type().map_err(inventory_error)?;
                if file_type.is_symlink() {
                    self.gaps.push(AnalysisGap::new(
                        path,
                        "Symbolic links are not followed by the analyzer.",
                    ));
                } else if file_type.is_dir() {
                    if !IGNORED_DIRECTORY_NAMES.contains(&name.as_str())
                        && !is_cargo_build_directory(&absolute, &parent, &name)
                    {
                        self.directories.insert(path.clone());
                        pending.push((entry.path(), path));
                    }
                } else if file_type.is_file() {
                    let size_bytes = entry.metadata().map_err(inventory_error)?.len();
                    self.insert(
                        path,
                        SnapshotFile {
                            size_bytes,
                            materialized: true,
                        },
                    )?;
                }
            }
        }
        Ok(())
    }
}

fn read_manifest(path: &Path) -> Result<SnapshotManifest, String> {
    let metadata = fs::symlink_metadata(path).map_err(inventory_error)?;
    if !metadata.is_file() || metadata.len() > MAX_MANIFEST_BYTES {
        return Err("snapshot manifest is not a regular file within the size limit".into());
    }
    let file = fs::File::open(path).map_err(inventory_error)?;
    serde_json::from_reader(BufReader::new(file))
        .map_err(|error| format!("cannot read snapshot manifest: {error}"))
}

fn is_cargo_build_directory(parent_absolute: &Path, parent: &str, name: &str) -> bool {
    name == CARGO_BUILD_DIRECTORY
        && (parent.is_empty()
            || is_regular_file(&parent_absolute.join(CARGO_MANIFEST))
            || is_regular_file(&parent_absolute.join(name).join(CACHE_DIRECTORY_TAG)))
}

fn is_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
}

fn inventory_error(error: std::io::Error) -> String {
    format!("cannot inventory snapshot: {error}")
}

fn read_error(error: std::io::Error) -> String {
    format!("cannot read snapshot file: {error}")
}

#[cfg(unix)]
fn open_without_following(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

#[cfg(not(unix))]
fn open_without_following(path: &Path) -> std::io::Result<fs::File> {
    if fs::symlink_metadata(path)?.file_type().is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "snapshot file is a symbolic link",
        ));
    }
    fs::File::open(path)
}

#[cfg(test)]
mod tests;
