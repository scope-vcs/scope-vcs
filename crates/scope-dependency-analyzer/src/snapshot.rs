use crate::{
    file_memory::LeftOut,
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

pub(crate) struct SnapshotError(pub(crate) String);

impl From<SnapshotError> for String {
    fn from(error: SnapshotError) -> Self {
        error.0
    }
}

pub(crate) struct SourceFile {
    pub(crate) path: String,
    pub(crate) bytes: u64,
}

pub(crate) fn is_source_file(path: &str) -> bool {
    SUPPORTED_SOURCE_EXTENSIONS.contains(&extension(file_name(path)).as_str())
}

#[derive(Clone, Default)]
pub(crate) struct MaterializedFiles {
    paths: Arc<HashSet<String>>,
    left_out: Arc<LeftOut>,
}

impl MaterializedFiles {
    pub(crate) fn contains(&self, path: &str) -> bool {
        self.left_out.note_if_needed(path);
        self.paths.contains(path)
    }
}

pub(crate) struct Inventory {
    pub(crate) root: PathBuf,
    pub(crate) all_files: Arc<HashSet<String>>,
    pub(crate) materialized_files: MaterializedFiles,
    pub(crate) directories: Arc<HashSet<String>>,
    pub(crate) configs: Vec<String>,
    pub(crate) sources: Vec<SourceFile>,
    pub(crate) unsupported_files: Vec<String>,
}

impl Inventory {
    pub(crate) fn leaving_out(mut self, left_out: &Arc<LeftOut>) -> Self {
        self.materialized_files.left_out = left_out.clone();
        self
    }

    pub(crate) fn absolute(&self, path: &str) -> Result<PathBuf, SnapshotError> {
        absolute_snapshot_path(&self.root, path)
    }

    pub(crate) fn materialized_path(&self, path: &str) -> Result<PathBuf, SnapshotError> {
        if !self.materialized_files.contains(path) {
            return Err(SnapshotError(format!(
                "snapshot file is not materialized: {path}"
            )));
        }
        self.absolute(path)
    }

    pub(crate) fn internal_package_names(&self) -> HashSet<String> {
        self.materialized_files
            .paths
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
) -> Result<PathBuf, SnapshotError> {
    let absolute = resolve_lexically(root, path);
    if is_outside(root, &absolute) {
        return Err(SnapshotError("snapshot path escapes its root".into()));
    }
    Ok(absolute)
}

pub(crate) fn inventory(
    requested_root: &Path,
    manifest_path: Option<&Path>,
) -> Result<Inventory, SnapshotError> {
    let root = fs::canonicalize(requested_root)
        .map_err(|error| SnapshotError(format!("cannot read snapshot directory: {error}")))?;
    if !root.is_dir() {
        return Err(SnapshotError("snapshot path is not a directory".into()));
    }

    let mut directories = HashSet::from([String::new()]);
    let files = match manifest_path {
        Some(manifest_path) => {
            let manifest = read_manifest(manifest_path)?;
            validate_manifest(&root, &manifest, &mut directories)?;
            manifest
                .files
                .into_iter()
                .filter(|entry| !is_in_ignored_directory(&entry.path))
                .collect()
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
            return Err(SnapshotError(format!("conflicting snapshot path: {path}")));
        }
        if materialized {
            materialized_files.insert(path.clone());
            if size_bytes > limits::MAX_SOURCE_BYTES {
                return Err(SnapshotError(format!(
                    "analyzer input file size limit exceeded ({} bytes): {path}",
                    limits::MAX_SOURCE_BYTES
                )));
            }
            total_input_bytes += size_bytes;
            if total_input_bytes > limits::MAX_TOTAL_SOURCE_BYTES {
                return Err(SnapshotError(format!(
                    "total analyzer input size limit exceeded ({} bytes)",
                    limits::MAX_TOTAL_SOURCE_BYTES
                )));
            }
        }
        if is_resolution_config(&path) {
            configs.push(path.clone());
        }
        if is_source_file(&path) {
            let bytes = if materialized { size_bytes } else { 0 };
            sources.push(SourceFile { path, bytes });
        } else if UNSUPPORTED_SOURCE_EXTENSIONS.contains(&extension(file_name(&path)).as_str()) {
            unsupported_files.push(path);
            if unsupported_files.len() > limits::MAX_UNSUPPORTED_SOURCES {
                return Err(SnapshotError(format!(
                    "unsupported source file limit exceeded ({})",
                    limits::MAX_UNSUPPORTED_SOURCES
                )));
            }
        }
    }

    configs.sort();
    sources.sort_by(|left, right| left.path.cmp(&right.path));
    unsupported_files.sort();
    Ok(Inventory {
        root,
        all_files: Arc::new(all_files),
        materialized_files: MaterializedFiles {
            paths: Arc::new(materialized_files),
            left_out: Arc::default(),
        },
        directories: Arc::new(directories),
        configs,
        sources,
        unsupported_files,
    })
}

fn read_manifest(path: &Path) -> Result<SnapshotManifest, SnapshotError> {
    let metadata = fs::symlink_metadata(path).map_err(inventory_error)?;
    if !metadata.is_file() || metadata.len() > MAX_MANIFEST_BYTES {
        return Err(SnapshotError(
            "snapshot manifest is not a regular file within the size limit".into(),
        ));
    }
    let file = fs::File::open(path).map_err(inventory_error)?;
    serde_json::from_reader(BufReader::new(file))
        .map_err(|error| SnapshotError(format!("cannot read snapshot manifest: {error}")))
}

fn validate_manifest(
    root: &Path,
    manifest: &SnapshotManifest,
    directories: &mut HashSet<String>,
) -> Result<(), SnapshotError> {
    check_file_limit(manifest.files.len())?;
    let mut checked_directories = HashSet::new();
    for file in &manifest.files {
        let path = &file.path;
        if !is_snapshot_manifest_path(path) {
            return Err(SnapshotError(format!(
                "invalid snapshot manifest path: {path:?}"
            )));
        }
        if is_in_ignored_directory(path) {
            continue;
        }
        for (index, _) in path.match_indices('/') {
            let parent = &path[..index];
            if !directories.contains(parent) {
                directories.insert(parent.to_owned());
            }
            if file.materialized && checked_directories.insert(parent) {
                let metadata = fs::symlink_metadata(root.join(parent)).map_err(inventory_error)?;
                if !metadata.is_dir() {
                    return Err(SnapshotError(format!(
                        "snapshot directory is not a regular directory: {parent}"
                    )));
                }
            }
        }
        if file.materialized {
            let metadata = fs::symlink_metadata(root.join(path)).map_err(inventory_error)?;
            if !metadata.is_file() || metadata.len() != file.size_bytes {
                return Err(SnapshotError(format!(
                    "snapshot file does not match manifest type or size: {path}"
                )));
            }
        }
    }
    Ok(())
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

pub fn is_in_ignored_directory(path: &str) -> bool {
    path.split('/')
        .rev()
        .skip(1)
        .any(|segment| IGNORED_DIRECTORY_NAMES.contains(&segment))
}

fn walk(
    root: &Path,
    known_directories: &mut HashSet<String>,
) -> Result<Vec<SnapshotManifestEntry>, SnapshotError> {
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
                return Err(SnapshotError(format!(
                    "symbolic links are not analyzed: {path}"
                )));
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

fn check_path_length(path: &str) -> Result<(), SnapshotError> {
    if path.len() > limits::MAX_PATH_BYTES {
        return Err(SnapshotError(format!(
            "path length limit exceeded ({} bytes)",
            limits::MAX_PATH_BYTES
        )));
    }
    Ok(())
}

fn check_file_limit(count: usize) -> Result<(), SnapshotError> {
    if count > limits::MAX_FILES {
        return Err(SnapshotError(format!(
            "file limit exceeded ({})",
            limits::MAX_FILES
        )));
    }
    Ok(())
}

fn inventory_error(error: std::io::Error) -> SnapshotError {
    SnapshotError(format!("cannot inventory snapshot: {error}"))
}
