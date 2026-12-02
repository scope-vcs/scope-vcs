use crate::views::{ViewId, Views};
use crate::{
    content::SourceBlob,
    policy::ScopePath,
    projection::LogicalCommitOrigin,
    repo_config::{HistoryRewriteRequest, RepoConfig},
    repository::Repository,
    visibility_changes::VisibilityChange,
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct HistoryRewriteResult {
    pub(super) visibility_changes: Vec<VisibilityChange>,
    pub(super) redacted_paths: BTreeSet<ScopePath>,
}

pub(super) struct HistoryRewriteInput<'a> {
    pub(super) config: &'a RepoConfig,
    pub(super) rewrites: &'a [HistoryRewriteRequest],
    pub(super) live_tree: &'a BTreeMap<ScopePath, SourceBlob>,
    pub(super) changed_paths: &'a BTreeSet<ScopePath>,
}

pub(super) fn redacted_label(
    views: &Views,
    rewrites: &[HistoryRewriteRequest],
    path: &ScopePath,
    label: &ViewId,
) -> ViewId {
    rewrites
        .iter()
        .filter(|rewrite| rewrite.matches_path(path))
        .fold(label.clone(), |label, rewrite| {
            rewrite.action.redacted_label(views, &label)
        })
}

#[derive(Default)]
struct PreservationInvalidation {
    first_index_by_view: BTreeMap<ViewId, usize>,
}

impl PreservationInvalidation {
    fn invalidate(&mut self, views: &Views, exposed: u16, index: usize) {
        for view in views.views_in_mask(exposed) {
            self.invalidate_view(view, index);
        }
    }

    fn invalidate_view(&mut self, view: &ViewId, index: usize) {
        self.first_index_by_view
            .entry(view.clone())
            .and_modify(|first| *first = (*first).min(index))
            .or_insert(index);
    }

    fn invalidates(&self, views: &Views, origin_view: &ViewId, index: usize) -> bool {
        let first = if views.get(origin_view).is_some() {
            self.first_index_by_view.get(origin_view).copied()
        } else {
            self.first_index_by_view.values().min().copied()
        };
        first.is_some_and(|first| index >= first)
    }
}

pub(super) fn apply_history_rewrites(
    repo: &mut Repository,
    input: HistoryRewriteInput<'_>,
) -> HistoryRewriteResult {
    let HistoryRewriteInput {
        config,
        rewrites,
        live_tree,
        changed_paths,
    } = input;

    if rewrites.is_empty() {
        return HistoryRewriteResult {
            visibility_changes: Vec::new(),
            redacted_paths: BTreeSet::new(),
        };
    }

    let views = config.views();
    let should_redact =
        |path: &ScopePath| rewrites.iter().any(|rewrite| rewrite.matches_path(path));
    let redact = |path: &ScopePath, label: &ViewId| redacted_label(views, rewrites, path, label);
    let exposed_by_redaction =
        |path: &ScopePath, label: &ViewId| views.exposed_views_mask(label, &redact(path, label));

    let commit_indexes = repo
        .graph
        .commits
        .iter()
        .enumerate()
        .map(|(index, commit)| (commit.id.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    let mut invalidation = PreservationInvalidation::default();
    for (index, commit) in repo.graph.commits.iter().enumerate() {
        if let LogicalCommitOrigin::RequestMerge {
            view: origin_view,
            commits,
            ..
        } = &commit.origin
            && commits
                .iter()
                .flat_map(|native| native.changed_paths.iter())
                .any(|path| !views.may_read(origin_view, &redact(path, origin_view)))
        {
            invalidation.invalidate_view(origin_view, index);
        }
        let exposed = commit.changes.iter().fold(0, |exposed, change| {
            exposed | exposed_by_redaction(&change.path, &change.label)
        });
        invalidation.invalidate(views, exposed, index);
    }
    for set in &repo.visibility_change_sets {
        let exposed = set.changes.iter().fold(0, |exposed, change| {
            exposed
                | exposed_by_redaction(&change.path, &change.old_label)
                | exposed_by_redaction(&change.path, &change.new_label)
        });
        let index = set
            .anchor_commit_id
            .as_deref()
            .and_then(|commit_id| commit_indexes.get(commit_id).copied())
            .map_or(0, |commit_index| commit_index + 1);
        invalidation.invalidate(views, exposed, index);
    }

    let mut redacted_paths = BTreeSet::new();
    for (index, commit) in repo.graph.commits.iter_mut().enumerate() {
        if let LogicalCommitOrigin::RequestMerge {
            view: origin_view,
            commits,
            preserve_commits,
            ..
        } = &mut commit.origin
        {
            if invalidation.invalidates(views, origin_view, index) {
                *preserve_commits = false;
            }
            for path in commits
                .iter()
                .flat_map(|native| native.changed_paths.iter())
                .filter(|path| should_redact(path))
            {
                redacted_paths.insert(path.clone());
            }
        }
        for change in &mut commit.changes {
            let label = redact(&change.path, &change.label);
            if label != change.label {
                change.label = label;
                redacted_paths.insert(change.path.clone());
            }
        }
    }

    for set in &mut repo.visibility_change_sets {
        set.changes.retain_mut(|change| {
            for label in [&mut change.old_label, &mut change.new_label] {
                let redacted = redact(&change.path, label);
                if redacted != *label {
                    *label = redacted;
                    redacted_paths.insert(change.path.clone());
                }
            }
            change.old_label != change.new_label
        });
    }
    repo.visibility_change_sets
        .retain(|set| !set.changes.is_empty() || set.views.is_some());

    let mut visibility_changes = Vec::new();
    for path in &redacted_paths {
        if changed_paths.contains(path) {
            continue;
        }
        let Some(current_content) = live_tree.get(path) else {
            continue;
        };
        let current_label = config.label_for_path(path);
        let redacted = redact(path, &current_label);
        if redacted == current_label {
            continue;
        }

        visibility_changes.push(VisibilityChange {
            path: path.clone(),
            old_label: redacted,
            new_label: current_label,
            current_content: Some(current_content.clone()),
        });
    }

    HistoryRewriteResult {
        visibility_changes,
        redacted_paths,
    }
}
