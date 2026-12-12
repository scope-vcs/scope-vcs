use crate::{
    limits,
    paths::{extension, file_name, is_outside, is_resolution_config, resolve_lexically},
};
use rayon::prelude::*;
use scope_domain::dependency_analysis::is_snapshot_materialized_input;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::{self, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

const SUPPORTED_SOURCE_EXTENSIONS: &[&str] =
    &[".cjs", ".cts", ".js", ".jsx", ".mjs", ".mts", ".ts", ".tsx"];

const UNSUPPORTED_SOURCE_EXTENSIONS: &[&str] = &[
    ".c", ".cc", ".clj", ".cljs", ".coffee", ".cpp", ".cs", ".dart", ".erl", ".ex", ".exs", ".fs",
    ".fsx", ".go", ".h", ".hpp", ".hrl", ".java", ".kt", ".kts", ".lua", ".php", ".pl", ".py",
    ".rb", ".rs", ".scala", ".svelte", ".swift", ".vue", ".astro",
];

pub const IGNORED_DIRECTORY_NAMES: &[&str] = &[".git", ".hg", ".svn", "node_modules"];
const MAX_MANIFEST_BYTES: u64 =
    (limits::MAX_FILES * (6 * limits::MAX_PATH_BYTES + 128) + 32) as u64;

pub const SNAPSHOT_MANIFEST_FILE: &str = "manifest.json";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SnapshotManifest {
    pub files: Vec<SnapshotManifestEntry>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SnapshotManifestEntry {
    pub path: String,
    pub size_bytes: u64,
    pub materialized: bool,
}

pub fn write_snapshot_manifest(path: &Path, manifest: &SnapshotManifest) -> io::Result<()> {
    let mut writer = BufWriter::new(fs::File::create(path)?);
    serde_json::to_writer(&mut writer, manifest).map_err(io::Error::other)?;
    writer.flush()
}

pub(crate) struct SourceFile {
    pub(crate) path: String,
    pub(crate) bytes: u64,
}

pub(crate) struct Inventory {
    pub(crate) root: PathBuf,
    pub(crate) all_files: Arc<HashSet<String>>,
    pub(crate) materialized_files: Arc<HashSet<String>>,
    pub(crate) directories: Arc<HashSet<String>>,
    pub(crate) configs: Vec<String>,
    pub(crate) sources: Vec<SourceFile>,
    pub(crate) unsupported_files: Vec<String>,
}

impl Inventory {
    pub(crate) fn absolute(&self, path: &str) -> Result<PathBuf, String> {
        absolute_snapshot_path(&self.root, path)
    }

    pub(crate) fn materialized_path(&self, path: &str) -> Result<PathBuf, String> {
        if !self.materialized_files.contains(path) {
            return Err(format!("snapshot file is not materialized: {path}"));
        }
        self.absolute(path)
    }

    pub(crate) fn internal_package_names(&self) -> HashSet<String> {
        self.materialized_files
            .par_iter()
            .filter(|path| *path == "package.json" || path.ends_with("/package.json"))
            .filter_map(|path| {
                let text = fs::read(self.absolute(path).ok()?).ok()?;
                let manifest: serde_json::Value = serde_json::from_slice(&text).ok()?;
                let name = manifest.get("name")?.as_str()?;
                (!name.is_empty()).then(|| name.to_owned())
            })
            .collect()
    }
}

pub(crate) fn absolute_snapshot_path(
    root: &Path,
    path: impl AsRef<Path>,
) -> Result<PathBuf, String> {
    let absolute = resolve_lexically(root, path);
    if is_outside(root, &absolute) {
        return Err("snapshot path escapes its root".into());
    }
    Ok(absolute)
}

pub fn canonical_snapshot_root(requested_root: &Path) -> Result<PathBuf, String> {
    let root = fs::canonicalize(requested_root)
        .map_err(|error| format!("cannot read snapshot directory: {error}"))?;
    if !root.is_dir() {
        return Err("snapshot path is not a directory".into());
    }

    Ok(root)
}

pub(crate) fn inventory(
    requested_root: &Path,
    manifest_path: Option<&Path>,
) -> Result<Inventory, String> {
    let root = canonical_snapshot_root(requested_root)?;
    let mut directories = HashSet::from([String::new()]);
    let files = match manifest_path {
        Some(manifest_path) => {
            let manifest = SnapshotManifest::read(manifest_path, MAX_MANIFEST_BYTES)?;
            check_file_limit(manifest.files.len())?;
            let mut files = Vec::new();
            for file in manifest.into_validated_files(&root) {
                let file = file?;
                for (index, _) in file.path.match_indices('/') {
                    let parent = &file.path[..index];
                    if !directories.contains(parent) {
                        directories.insert(parent.to_owned());
                    }
                }
                files.push(file);
            }
            files
        }
        None => walk(&root, &mut directories)?,
    };
    let mut all_files = HashSet::new();
    let mut materialized_files = HashSet::new();
    let mut configs = Vec::new();
    let mut sources = Vec::new();
    let mut unsupported_files = Vec::new();
    let mut total_input_bytes = 0_u64;
    for SnapshotManifestEntry {
        path,
        size_bytes,
        materialized,
    } in files
    {
        if !all_files.insert(path.clone()) || directories.contains(&path) {
            return Err(format!("conflicting snapshot path: {path}"));
        }
        if materialized {
            materialized_files.insert(path.clone());
            if size_bytes > limits::MAX_SOURCE_BYTES {
                return Err(format!(
                    "analyzer input file size limit exceeded ({} bytes): {path}",
                    limits::MAX_SOURCE_BYTES
                ));
            }
            total_input_bytes += size_bytes;
            if total_input_bytes > limits::MAX_TOTAL_SOURCE_BYTES {
                return Err(format!(
                    "total analyzer input size limit exceeded ({} bytes)",
                    limits::MAX_TOTAL_SOURCE_BYTES
                ));
            }
        }
        if is_resolution_config(&path) {
            configs.push(path.clone());
        }
        let extension = extension(file_name(&path));
        if SUPPORTED_SOURCE_EXTENSIONS.contains(&extension.as_str()) {
            let bytes = if materialized { size_bytes } else { 0 };
            sources.push(SourceFile { path, bytes });
        } else if UNSUPPORTED_SOURCE_EXTENSIONS.contains(&extension.as_str()) {
            unsupported_files.push(path);
            if unsupported_files.len() > limits::MAX_UNSUPPORTED_SOURCES {
                return Err(format!(
                    "unsupported source file limit exceeded ({})",
                    limits::MAX_UNSUPPORTED_SOURCES
                ));
            }
        }
    }

    configs.sort();
    sources.sort_by(|left, right| left.path.cmp(&right.path));
    unsupported_files.sort();
    Ok(Inventory {
        root,
        all_files: Arc::new(all_files),
        materialized_files: Arc::new(materialized_files),
        directories: Arc::new(directories),
        configs,
        sources,
        unsupported_files,
    })
}

impl SnapshotManifest {
    pub fn read(path: &Path, max_bytes: u64) -> Result<Self, String> {
        let metadata = fs::symlink_metadata(path).map_err(inventory_error)?;
        if !metadata.is_file() || metadata.len() > max_bytes {
            return Err("snapshot manifest is not a regular file within the size limit".into());
        }
        let file = fs::File::open(path).map_err(inventory_error)?;
        serde_json::from_reader(BufReader::new(file))
            .map_err(|error| format!("cannot read snapshot manifest: {error}"))
    }

    pub fn into_validated_files(
        self,
        root: &Path,
    ) -> impl Iterator<Item = Result<SnapshotManifestEntry, String>> {
        let mut checked = HashSet::new();
        self.files.into_iter().filter_map(move |file| {
            let path = &file.path;
            if !is_snapshot_manifest_path(path) {
                return Some(Err(format!("invalid snapshot manifest path: {path:?}")));
            }
            if is_in_ignored_directory(path) {
                return None;
            }
            if file.materialized
                && let Err(error) = file.check_materialized(root, &mut checked)
            {
                return Some(Err(error));
            }
            Some(Ok(file))
        })
    }
}

impl SnapshotManifestEntry {
    fn check_materialized(&self, root: &Path, checked: &mut HashSet<String>) -> Result<(), String> {
        let path = &self.path;
        for (index, _) in path.match_indices('/') {
            let parent = &path[..index];
            if !checked.contains(parent) {
                checked.insert(parent.to_owned());
                let metadata = fs::symlink_metadata(root.join(parent)).map_err(inventory_error)?;
                if !metadata.is_dir() {
                    return Err(format!(
                        "snapshot directory is not a regular directory: {parent}"
                    ));
                }
            }
        }
        let metadata = fs::symlink_metadata(root.join(path)).map_err(inventory_error)?;
        if !metadata.is_file() || metadata.len() != self.size_bytes {
            return Err(format!(
                "snapshot file does not match manifest type or size: {path}"
            ));
        }
        Ok(())
    }
}

pub fn is_snapshot_manifest_path(path: &str) -> bool {
    path.len() <= limits::MAX_PATH_BYTES
        && !path.contains(['\\', '\0'])
        && path.split('/').all(valid_path_component)
}

fn valid_path_component(part: &str) -> bool {
    if cfg!(windows) && (part.contains(':') || part.ends_with(['.', ' '])) {
        return false;
    }
    !part.is_empty() && !matches!(part, "." | "..") && !part.eq_ignore_ascii_case(".git")
}

fn is_in_ignored_directory(path: &str) -> bool {
    path.split('/')
        .rev()
        .skip(1)
        .any(|segment| IGNORED_DIRECTORY_NAMES.contains(&segment))
}

fn walk(
    root: &Path,
    known_directories: &mut HashSet<String>,
) -> Result<Vec<SnapshotManifestEntry>, String> {
    let mut files = Vec::new();
    let mut directories = vec![(root.to_path_buf(), String::new())];
    while let Some((absolute, parent)) = directories.pop() {
        let mut entries = fs::read_dir(&absolute)
            .and_then(|entries| entries.collect::<Result<Vec<_>, _>>())
            .map_err(inventory_error)?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = if parent.is_empty() {
                name.clone()
            } else {
                format!("{parent}/{name}")
            };
            check_path_length(&path)?;
            let file_type = entry.file_type().map_err(inventory_error)?;
            if file_type.is_symlink() {
                return Err(format!("symbolic links are not analyzed: {path}"));
            }
            if file_type.is_dir() {
                if !IGNORED_DIRECTORY_NAMES.contains(&name.as_str()) {
                    known_directories.insert(path.clone());
                    directories.push((entry.path(), path));
                }
                continue;
            }
            if !file_type.is_file() {
                continue;
            }

            check_file_limit(files.len() + 1)?;
            let size = entry.metadata().map_err(inventory_error)?.len();
            let size_bytes = if is_snapshot_materialized_input(&path, size) {
                size
            } else {
                0
            };
            files.push(SnapshotManifestEntry {
                path,
                size_bytes,
                materialized: true,
            });
        }
    }

    Ok(files)
}

fn check_path_length(path: &str) -> Result<(), String> {
    if path.len() > limits::MAX_PATH_BYTES {
        return Err(format!(
            "path length limit exceeded ({} bytes)",
            limits::MAX_PATH_BYTES
        ));
    }
    Ok(())
}

fn check_file_limit(count: usize) -> Result<(), String> {
    if count > limits::MAX_FILES {
        return Err(format!("file limit exceeded ({})", limits::MAX_FILES));
    }
    Ok(())
}

fn inventory_error(error: std::io::Error) -> String {
    format!("cannot inventory snapshot: {error}")
}
