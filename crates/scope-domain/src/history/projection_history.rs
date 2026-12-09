use super::{FileChangeKind, HistoryEntryFile, visibility_change_id};
use crate::{
    content::SourceBlob,
    policy::ScopePath,
    projection::{ProjectedChange, Projection, ProjectionMaterialization},
    views::ZoneId,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Default)]
pub(super) struct ProjectedAction {
    pub author: Option<String>,
    pub message: String,
    pub files: Vec<HistoryEntryFile>,
    pub paths: BTreeSet<ScopePath>,
    pub preserves_git_commits: bool,
}

#[derive(Default)]
pub(super) struct ProjectionHistory {
    pub actions: HashMap<String, ProjectedAction>,
    pub visibility: HashMap<String, Option<HistoryEntryFile>>,
    pub boundaries: HashMap<String, Vec<(ScopePath, ZoneId)>>,
}

impl ProjectionHistory {
    pub(super) fn replay(
        mut tree: BTreeMap<ScopePath, SourceBlob>,
        projection: Projection,
    ) -> Self {
        let mut result = Self::default();
        for commit in projection.commits {
            if let Some(set_id) = commit.visibility_change_set_id {
                for change in commit.changes {
                    let touches_visible_path =
                        tree.contains_key(&change.path) || change.new_content.is_some();
                    let id = visibility_change_id(&set_id, &change.path);
                    let boundary = (change.path.clone(), change.label.clone());
                    let file = apply_change(&mut tree, change);
                    if touches_visible_path {
                        result.visibility.insert(id, file);
                        result
                            .boundaries
                            .entry(set_id.clone())
                            .or_default()
                            .push(boundary);
                    }
                }
            } else {
                let action = result.actions.entry(commit.logical_commit_id).or_default();
                action.preserves_git_commits |= matches!(
                    commit.materialization,
                    ProjectionMaterialization::PreserveGitCommit { .. }
                );
                action.author = commit.author;
                action.message = commit.message;
                for change in commit.changes {
                    action.paths.insert(change.path.clone());
                    if let Some(file) = apply_change(&mut tree, change) {
                        action.files.push(file);
                    }
                }
            }
        }
        result
    }
}

fn apply_change(
    tree: &mut BTreeMap<ScopePath, SourceBlob>,
    change: ProjectedChange,
) -> Option<HistoryEntryFile> {
    let old_content = tree.get(&change.path).cloned();
    let new_content = change.new_content;
    match &new_content {
        Some(blob) => {
            tree.insert(change.path.clone(), blob.clone());
        }
        None => {
            tree.remove(&change.path);
        }
    }
    if source_content_matches(old_content.as_ref(), new_content.as_ref()) {
        return None;
    }
    let kind = match (&old_content, &new_content) {
        (None, Some(_)) => FileChangeKind::Added,
        (Some(_), Some(_)) => FileChangeKind::Modified,
        (Some(_), None) => FileChangeKind::Deleted,
        (None, None) => return None,
    };
    Some(HistoryEntryFile {
        path: change.path,
        kind,
        old_content,
        new_content,
        label: change.label,
    })
}

fn source_content_matches(left: Option<&SourceBlob>, right: Option<&SourceBlob>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => {
            left.sha256 == right.sha256
                && left.git_oid == right.git_oid
                && left.git_file_mode == right.git_file_mode
                && left.size_bytes == right.size_bytes
        }
        (None, None) => true,
        _ => false,
    }
}
