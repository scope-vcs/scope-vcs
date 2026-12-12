use crate::{model::AnalysisGap, paths};
use scope_dependency_analyzer::{
    IGNORED_DIRECTORY_NAMES, SnapshotManifest, canonical_snapshot_root,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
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
}

impl Snapshot {
    pub(crate) fn open(root: &Path, manifest: Option<&Path>) -> Result<Self, String> {
        let root = canonical_snapshot_root(root)?;
        let mut snapshot = Self {
            root,
            files: BTreeMap::new(),
            directories: BTreeSet::from([String::new()]),
            gaps: Vec::new(),
        };
        match manifest {
            Some(path) => {
                let manifest = SnapshotManifest::read(path, MAX_MANIFEST_BYTES)?;
                for file in manifest.into_validated_files(&snapshot.root.clone()) {
                    let file = file?;
                    snapshot.insert(file.path, file.size_bytes, file.materialized)?;
                }
            }
            None => snapshot.walk()?,
        }
        Ok(snapshot)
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
        self.paths()
            .filter(move |path| paths::file_name(path) == name)
    }

    pub(crate) fn files_in<'a>(&'a self, directory: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.paths()
            .filter(move |path| paths::parent(path) == directory)
    }

    pub(crate) fn subdirectories<'a>(
        &'a self,
        directory: &'a str,
    ) -> impl Iterator<Item = &'a str> + 'a {
        self.directories
            .iter()
            .map(String::as_str)
            .filter(move |path| !path.is_empty() && paths::parent(path) == directory)
    }

    pub(crate) fn read(&self, path: &str) -> Result<String, String> {
        let file = self
            .file(path)
            .ok_or_else(|| "file is not present in the snapshot".to_owned())?;
        if !file.materialized {
            return Err("file is not materialized in the snapshot".into());
        }
        if file.size_bytes > MAX_SOURCE_BYTES {
            return Err(format!(
                "file exceeds the {MAX_SOURCE_BYTES} byte analyzer input limit"
            ));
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

    fn insert(&mut self, path: String, size_bytes: u64, materialized: bool) -> Result<(), String> {
        if self.files.len() >= MAX_FILES {
            return Err(format!("snapshot file limit exceeded ({MAX_FILES})"));
        }
        let mut directory = paths::parent(&path);
        while !directory.is_empty() && self.directories.insert(directory.to_owned()) {
            directory = paths::parent(directory);
        }
        let file = SnapshotFile {
            size_bytes,
            materialized,
        };
        if self.directories.contains(&path) || self.files.insert(path.clone(), file).is_some() {
            return Err(format!("conflicting snapshot path: {path}"));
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
                    self.insert(path, size_bytes, true)?;
                }
            }
        }
        Ok(())
    }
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
