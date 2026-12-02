use crate::{GitTreePath, GitTreePathError};
use scope_domain::{
    content::{SourceBlob, is_supported_git_file_mode},
    content_ref::git_object_oid,
    policy::ScopePath,
    projection::{ProjectedCommit, Projection, ProjectionMaterialization},
};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
};
use thiserror::Error;

pub const PROJECTION_IDENTITY_VERSION: i16 = 2;

const GENERATED_COMMIT_NAME: &str = "Scope";
const GENERATED_COMMIT_EMAIL: &str = "scope@example.invalid";
const GENERATED_COMMIT_TIME: &str = "946684800 +0000";

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ProjectionIdentityError {
    #[error(transparent)]
    InvalidPath(#[from] GitTreePathError),
    #[error("projected Git path {path} conflicts with another file or directory")]
    PathConflict { path: String },
    #[error("projected Git path {path} has unsupported mode {mode}")]
    UnsupportedMode { path: String, mode: String },
    #[error("projected Git object ID for {field} must be a 40-character hexadecimal SHA-1")]
    InvalidObjectId { field: &'static str },
    #[error("preserved Git commit identity does not match projected identity")]
    PreservedCommitIdentityMismatch,
    #[error("preserved Git commit tree does not match the projected tree")]
    PreservedCommitTreeMismatch,
    #[error("preserved Git history requires an existing generated projection base")]
    MissingPreservedCommitBase,
    #[error("preserved Git history does not descend from the current projected head")]
    PreservedHistoryNotDescendant,
    #[error("stored projection tree {path} does not match its parent")]
    StoredTreeMismatch { path: String },
    #[error("stored projection tree {path} was not loaded")]
    StoredTreeNotLoaded { path: String },
}

impl ProjectionIdentityError {
    pub fn is_stored_tree_mismatch(&self) -> bool {
        matches!(
            self,
            Self::StoredTreeMismatch { .. } | Self::StoredTreeNotLoaded { .. }
        )
    }
}

pub fn projection_head_oid(
    projection: &Projection,
) -> Result<Option<String>, ProjectionIdentityError> {
    Ok(projection_commit_oids(projection)?.pop())
}

pub fn projection_commit_oids(
    projection: &Projection,
) -> Result<Vec<String>, ProjectionIdentityError> {
    ProjectionHead::default().apply_each(&projection.commits)
}

#[derive(Clone, Default)]
pub struct ProjectionHead {
    tree: Tree,
    pub oid: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectionTreeDirectory {
    pub path: String,
    pub entries: Vec<u8>,
}

pub fn projection_tree_ancestors<'a>(
    paths: impl IntoIterator<Item = &'a ScopePath>,
) -> Result<BTreeSet<String>, ProjectionIdentityError> {
    let mut directories = BTreeSet::from([String::new()]);
    for path in paths {
        let path = GitTreePath::from_scope_path(path)?;
        let path = path.as_str();
        directories.extend(
            path.match_indices('/')
                .map(|(index, _)| path[..index].to_string()),
        );
    }
    Ok(directories)
}

impl ProjectionHead {
    pub fn resume(
        oid: Option<String>,
        root_tree_oid: Option<&str>,
        directories: impl IntoIterator<Item = ProjectionTreeDirectory>,
    ) -> Result<Self, ProjectionIdentityError> {
        let mut directories = directories
            .into_iter()
            .map(|directory| (directory.path, directory.entries))
            .collect::<BTreeMap<_, _>>();
        let root =
            directories
                .remove("")
                .ok_or_else(|| ProjectionIdentityError::StoredTreeNotLoaded {
                    path: String::new(),
                })?;
        let tree = Tree::parse("", &root)?;
        if tree.cached_oid != root_tree_oid.and_then(|oid| parse_oid(oid, "root tree").ok()) {
            return Err(ProjectionIdentityError::StoredTreeMismatch {
                path: String::new(),
            });
        }
        let mut head = Self { tree, oid };
        head.load_sorted(directories)?;
        Ok(head)
    }

    pub fn load(
        &mut self,
        directories: impl IntoIterator<Item = ProjectionTreeDirectory>,
    ) -> Result<(), ProjectionIdentityError> {
        self.load_sorted(
            directories
                .into_iter()
                .filter(|directory| !directory.path.is_empty())
                .map(|directory| (directory.path, directory.entries))
                .collect(),
        )
    }

    fn load_sorted(
        &mut self,
        directories: BTreeMap<String, Vec<u8>>,
    ) -> Result<(), ProjectionIdentityError> {
        for (path, entries) in directories {
            self.tree.load(&path, &entries)?;
        }
        Ok(())
    }

    pub fn unloaded_directories(&self, directories: &BTreeSet<String>) -> BTreeSet<String> {
        directories
            .iter()
            .filter(|path| !path.is_empty() && self.tree.reaches_stored(path))
            .cloned()
            .collect()
    }

    pub fn root_tree_oid(&mut self) -> Result<String, ProjectionIdentityError> {
        Ok(hex::encode(self.tree.oid()?))
    }

    pub fn directories(&mut self) -> Result<Vec<ProjectionTreeDirectory>, ProjectionIdentityError> {
        let mut directories = Vec::new();
        self.tree
            .collect_directories(String::new(), &mut directories)?;
        Ok(directories)
    }

    pub fn top_level_paths(&self) -> Result<Vec<ScopePath>, ProjectionIdentityError> {
        self.tree
            .entries
            .keys()
            .map(|name| Ok(GitTreePath::parse(name.as_str())?.to_scope_path()))
            .collect()
    }

    pub fn apply(&mut self, commits: &[ProjectedCommit]) -> Result<(), ProjectionIdentityError> {
        self.apply_each(commits).map(|_| ())
    }

    pub fn apply_each(
        &mut self,
        commits: &[ProjectedCommit],
    ) -> Result<Vec<String>, ProjectionIdentityError> {
        let Self {
            tree,
            oid: parent_oid,
        } = self;
        let mut commit_oids = Vec::with_capacity(commits.len());
        let mut native_range: Option<NativeRange> = None;
        for commit in commits {
            if let Some(range) =
                native_range.take_if(|range| range.logical_commit_id != commit.logical_commit_id)
            {
                validate_native_range(range, &tree.oid()?)?;
            }

            let mut delta = BTreeMap::<GitTreePath, Option<TreeFile>>::new();
            for change in &commit.changes {
                let path = GitTreePath::from_scope_path(&change.path)?;
                match &change.new_content {
                    Some(blob) => {
                        let file = tree_file(change.path.as_str(), blob)?;
                        delta.insert(path, Some(file));
                    }
                    None => {
                        delta.insert(path, None);
                    }
                }
            }
            for (path, file) in &delta {
                if file.is_none() {
                    tree.remove(path.as_str())?;
                }
            }
            for (path, file) in delta {
                if let Some(file) = file {
                    tree.insert(path.as_str(), file)?;
                }
            }

            let tree_oid = tree.oid()?;
            *parent_oid = Some(match &commit.materialization {
                ProjectionMaterialization::Generate => {
                    if let Some(range) = native_range.take() {
                        validate_native_range(range, &tree_oid)?;
                    }
                    generated_commit_oid(
                        &tree_oid,
                        parent_oid.as_deref(),
                        &format!("{}\n", commit.message),
                    )
                }
                ProjectionMaterialization::PreserveGitCommit {
                    oid,
                    parent_oids,
                    tree_oid: expected_tree_oid,
                } => {
                    if oid != &commit.projected_id {
                        return Err(ProjectionIdentityError::PreservedCommitIdentityMismatch);
                    }
                    let oid = parse_oid(oid, "preserved commit")?;
                    let expected_tree_oid = parse_oid(expected_tree_oid, "preserved tree")?;
                    let oid = hex::encode(oid);
                    let base_oid = parent_oid
                        .as_ref()
                        .ok_or(ProjectionIdentityError::MissingPreservedCommitBase)?;
                    let range = native_range.get_or_insert_with(|| NativeRange {
                        logical_commit_id: commit.logical_commit_id.clone(),
                        base_oid: base_oid.clone(),
                        expected_tree_oid,
                        descendants_of_base: BTreeSet::new(),
                        head_descends_from_base: false,
                    });
                    let descends_from_base = parent_oids.iter().any(|parent| {
                        parent == &range.base_oid || range.descendants_of_base.contains(parent)
                    });
                    if descends_from_base {
                        range.descendants_of_base.insert(oid.clone());
                    }
                    range.expected_tree_oid = expected_tree_oid;
                    range.head_descends_from_base = descends_from_base;
                    oid
                }
            });
            commit_oids.extend(parent_oid.clone());
        }
        if let Some(range) = native_range {
            validate_native_range(range, &tree.oid()?)?;
        }
        Ok(commit_oids)
    }
}

fn tree_file(path: &str, blob: &SourceBlob) -> Result<TreeFile, ProjectionIdentityError> {
    if !is_supported_git_file_mode(&blob.git_file_mode) {
        return Err(ProjectionIdentityError::UnsupportedMode {
            path: path.to_string(),
            mode: blob.git_file_mode.clone(),
        });
    }
    Ok(TreeFile {
        mode: blob.git_file_mode.clone(),
        oid: parse_oid(&blob.git_oid, "blob")?,
    })
}

struct NativeRange {
    logical_commit_id: String,
    base_oid: String,
    expected_tree_oid: [u8; 20],
    descendants_of_base: BTreeSet<String>,
    head_descends_from_base: bool,
}

fn validate_native_range(
    range: NativeRange,
    projected_tree_oid: &[u8; 20],
) -> Result<(), ProjectionIdentityError> {
    if &range.expected_tree_oid != projected_tree_oid {
        return Err(ProjectionIdentityError::PreservedCommitTreeMismatch);
    }
    if range.head_descends_from_base {
        Ok(())
    } else {
        Err(ProjectionIdentityError::PreservedHistoryNotDescendant)
    }
}

fn parse_oid(value: &str, field: &'static str) -> Result<[u8; 20], ProjectionIdentityError> {
    let bytes = hex::decode(value)
        .ok()
        .filter(|bytes| bytes.len() == 20)
        .ok_or(ProjectionIdentityError::InvalidObjectId { field })?;
    let mut oid = [0_u8; 20];
    oid.copy_from_slice(&bytes);
    Ok(oid)
}

fn generated_commit_oid(tree_oid: &[u8; 20], parent_oid: Option<&str>, message: &str) -> String {
    let tree_oid = hex::encode(tree_oid);
    let mut payload = format!("tree {tree_oid}\n");
    if let Some(parent_oid) = parent_oid {
        payload.push_str(&format!("parent {parent_oid}\n"));
    }
    payload.push_str(&format!(
        "author {GENERATED_COMMIT_NAME} <{GENERATED_COMMIT_EMAIL}> {GENERATED_COMMIT_TIME}\n\
         committer {GENERATED_COMMIT_NAME} <{GENERATED_COMMIT_EMAIL}> {GENERATED_COMMIT_TIME}\n\n\
         {message}"
    ));
    git_object_oid("commit", payload.as_bytes())
}

#[derive(Clone)]
struct TreeFile {
    mode: String,
    oid: [u8; 20],
}

#[derive(Clone, Default)]
struct Tree {
    entries: BTreeMap<String, TreeEntry>,
    cached_oid: Option<[u8; 20]>,
}

#[derive(Clone)]
enum TreeEntry {
    File(TreeFile),
    Directory(Tree),
    Stored([u8; 20]),
}

const DIRECTORY_MODE: &str = "40000";

impl Tree {
    fn parse(path: &str, payload: &[u8]) -> Result<Self, ProjectionIdentityError> {
        let mismatch = || ProjectionIdentityError::StoredTreeMismatch {
            path: path.to_string(),
        };
        let mut entries = BTreeMap::new();
        let mut rest = payload;
        while !rest.is_empty() {
            let mode_end = rest
                .iter()
                .position(|byte| *byte == b' ')
                .ok_or_else(mismatch)?;
            let name_end = rest
                .iter()
                .position(|byte| *byte == 0)
                .ok_or_else(mismatch)?;
            let oid_end = name_end + 21;
            if name_end < mode_end || rest.len() < oid_end {
                return Err(mismatch());
            }
            let mode = std::str::from_utf8(&rest[..mode_end]).map_err(|_| mismatch())?;
            let name =
                std::str::from_utf8(&rest[mode_end + 1..name_end]).map_err(|_| mismatch())?;
            let mut oid = [0_u8; 20];
            oid.copy_from_slice(&rest[name_end + 1..oid_end]);
            let entry = if mode == DIRECTORY_MODE {
                TreeEntry::Stored(oid)
            } else {
                TreeEntry::File(TreeFile {
                    mode: mode.to_string(),
                    oid,
                })
            };
            entries.insert(name.to_string(), entry);
            rest = &rest[oid_end..];
        }
        Ok(Self {
            entries,
            cached_oid: Some(parse_oid(&git_object_oid("tree", payload), "tree")?),
        })
    }

    fn load(&mut self, path: &str, payload: &[u8]) -> Result<(), ProjectionIdentityError> {
        let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
        let parent =
            parent
                .split('/')
                .filter(|name| !name.is_empty())
                .try_fold(&mut *self, |tree, name| match tree.entries.get_mut(name) {
                    Some(TreeEntry::Directory(directory)) => Some(directory),
                    Some(TreeEntry::File(_) | TreeEntry::Stored(_)) | None => None,
                });
        let Some(entry) = parent.and_then(|parent| parent.entries.get_mut(name)) else {
            return Ok(());
        };
        let TreeEntry::Stored(oid) = entry else {
            return Ok(());
        };
        let directory = Self::parse(path, payload)?;
        if directory.cached_oid != Some(*oid) {
            return Err(ProjectionIdentityError::StoredTreeMismatch {
                path: path.to_string(),
            });
        }
        *entry = TreeEntry::Directory(directory);
        Ok(())
    }

    fn reaches_stored(&self, path: &str) -> bool {
        let (name, rest) = path.split_once('/').unwrap_or((path, ""));
        match self.entries.get(name) {
            Some(TreeEntry::Stored(_)) => true,
            Some(TreeEntry::Directory(directory)) => {
                !rest.is_empty() && directory.reaches_stored(rest)
            }
            Some(TreeEntry::File(_)) | None => false,
        }
    }

    fn insert(&mut self, path: &str, file: TreeFile) -> Result<(), ProjectionIdentityError> {
        let Some((name, rest)) = path.split_once('/') else {
            if matches!(
                self.entries.get(path),
                Some(TreeEntry::Directory(_) | TreeEntry::Stored(_))
            ) {
                return Err(ProjectionIdentityError::PathConflict {
                    path: path.to_string(),
                });
            }
            self.entries.insert(path.to_string(), TreeEntry::File(file));
            self.cached_oid = None;
            return Ok(());
        };

        let entry = self
            .entries
            .entry(name.to_string())
            .or_insert_with(|| TreeEntry::Directory(Tree::default()));
        match entry {
            TreeEntry::Directory(directory) => {
                directory.insert(rest, file)?;
                self.cached_oid = None;
                Ok(())
            }
            TreeEntry::Stored(_) => Err(ProjectionIdentityError::StoredTreeNotLoaded {
                path: path.to_string(),
            }),
            TreeEntry::File(_) => Err(ProjectionIdentityError::PathConflict {
                path: path.to_string(),
            }),
        }
    }

    fn remove(&mut self, path: &str) -> Result<bool, ProjectionIdentityError> {
        let changed = if let Some((name, rest)) = path.split_once('/') {
            let (changed, empty) = match self.entries.get_mut(name) {
                Some(TreeEntry::Directory(directory)) => {
                    let changed = directory.remove(rest)?;
                    (changed, directory.entries.is_empty())
                }
                Some(TreeEntry::Stored(_)) => {
                    return Err(ProjectionIdentityError::StoredTreeNotLoaded {
                        path: path.to_string(),
                    });
                }
                Some(TreeEntry::File(_)) | None => (false, false),
            };
            if empty {
                self.entries.remove(name);
            }
            changed
        } else if matches!(self.entries.get(path), Some(TreeEntry::File(_))) {
            self.entries.remove(path);
            true
        } else {
            false
        };
        if changed {
            self.cached_oid = None;
        }
        Ok(changed)
    }

    fn oid(&mut self) -> Result<[u8; 20], ProjectionIdentityError> {
        if let Some(oid) = self.cached_oid {
            return Ok(oid);
        }
        let oid = parse_oid(&git_object_oid("tree", &self.payload()?), "tree")?;
        self.cached_oid = Some(oid);
        Ok(oid)
    }

    fn payload(&mut self) -> Result<Vec<u8>, ProjectionIdentityError> {
        let mut entries = self.entries.iter_mut().collect::<Vec<_>>();
        entries.sort_by(|(left_name, left_entry), (right_name, right_entry)| {
            git_tree_name_cmp(
                left_name,
                left_entry.is_directory(),
                right_name,
                right_entry.is_directory(),
            )
        });

        let mut payload = Vec::new();
        for (name, entry) in entries {
            let (mode, oid) = match entry {
                TreeEntry::File(file) => (file.mode.as_str(), file.oid),
                TreeEntry::Directory(directory) => (DIRECTORY_MODE, directory.oid()?),
                TreeEntry::Stored(oid) => (DIRECTORY_MODE, *oid),
            };
            payload.extend_from_slice(mode.as_bytes());
            payload.push(b' ');
            payload.extend_from_slice(name.as_bytes());
            payload.push(0);
            payload.extend_from_slice(&oid);
        }
        Ok(payload)
    }

    fn collect_directories(
        &mut self,
        path: String,
        directories: &mut Vec<ProjectionTreeDirectory>,
    ) -> Result<(), ProjectionIdentityError> {
        directories.push(ProjectionTreeDirectory {
            entries: self.payload()?,
            path: path.clone(),
        });
        for (name, entry) in &mut self.entries {
            if let TreeEntry::Directory(directory) = entry {
                let child = if path.is_empty() {
                    name.clone()
                } else {
                    format!("{path}/{name}")
                };
                directory.collect_directories(child, directories)?;
            }
        }
        Ok(())
    }
}

impl TreeEntry {
    fn is_directory(&self) -> bool {
        matches!(self, Self::Directory(_) | Self::Stored(_))
    }
}

fn git_tree_name_cmp(
    left: &str,
    left_directory: bool,
    right: &str,
    right_directory: bool,
) -> Ordering {
    let left = left
        .as_bytes()
        .iter()
        .copied()
        .chain(left_directory.then_some(b'/'));
    let right = right
        .as_bytes()
        .iter()
        .copied()
        .chain(right_directory.then_some(b'/'));
    left.cmp(right)
}

#[cfg(test)]
mod tests;
