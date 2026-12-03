use crate::views::{ViewId, Views, ZoneId};
use crate::{
    content::SourceBlob,
    policy::ScopePath,
    projection::{FoldIndex, LabelledTree, LogicalCommitOrigin, fold_order},
    repo_config::{HistoryRewriteRequest, RepoConfig},
    repository::Repository,
    visibility_changes::VisibilityChange,
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct HistoryRewriteResult {
    pub(super) visibility_changes: Vec<VisibilityChange>,
    pub(super) history_labels: BTreeMap<ScopePath, ZoneId>,
}

pub(super) struct HistoryRewriteInput<'a> {
    pub(super) config: &'a RepoConfig,
    pub(super) rewrites: &'a [HistoryRewriteRequest],
    pub(super) live_tree: &'a BTreeMap<ScopePath, SourceBlob>,
    pub(super) changed_paths: &'a BTreeSet<ScopePath>,
}

fn redacted_zone(
    historical: &Views,
    current: &Views,
    rewrites: &[HistoryRewriteRequest],
    path: &ScopePath,
    zone: &ZoneId,
) -> ZoneId {
    rewrites
        .iter()
        .filter(|rewrite| rewrite.matches_path(path))
        .fold(zone.clone(), |zone, rewrite| {
            rewrite.action.redacted_zone(historical, current, &zone)
        })
}

struct HistoricalViews {
    epochs: Vec<Views>,
    commit_epochs: Vec<usize>,
    set_epochs: Vec<(usize, usize)>,
}

impl HistoricalViews {
    fn new(repo: &Repository) -> Self {
        let mut epochs = vec![repo.initial_views()];
        let mut commit_epochs = vec![0; repo.graph.commits.len()];
        let mut set_epochs = vec![(0, 0); repo.visibility_change_sets.len()];
        for step in fold_order(&repo.graph, &repo.visibility_change_sets) {
            let epoch = epochs.len() - 1;
            match step {
                FoldIndex::Commit(index) => commit_epochs[index] = epoch,
                FoldIndex::Set(index) => {
                    set_epochs[index] = match &repo.visibility_change_sets[index].views {
                        Some(transition) => {
                            epochs.push(transition.before.clone());
                            epochs.push(transition.after.clone());
                            (epoch + 1, epoch + 2)
                        }
                        None => (epoch, epoch),
                    }
                }
            }
        }
        Self {
            epochs,
            commit_epochs,
            set_epochs,
        }
    }

    fn at_commit(&self, index: usize) -> &Views {
        &self.epochs[self.commit_epochs[index]]
    }

    fn around_set(&self, index: usize) -> (&Views, &Views) {
        let (before, after) = self.set_epochs[index];
        (&self.epochs[before], &self.epochs[after])
    }
}

#[derive(Default)]
struct PreservationInvalidation {
    first_index_by_view: BTreeMap<ViewId, usize>,
}

impl PreservationInvalidation {
    fn invalidate(&mut self, views: &Views, exposed: u64, index: usize) {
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
            history_labels: BTreeMap::new(),
        };
    }

    let current = config.views();
    let should_redact =
        |path: &ScopePath| rewrites.iter().any(|rewrite| rewrite.matches_path(path));
    let redact = |historical: &Views, path: &ScopePath, zone: &ZoneId| {
        redacted_zone(historical, current, rewrites, path, zone)
    };
    let mut invalidation = PreservationInvalidation::default();
    let mut invalidate_exposed = |historical: &Views, path: &ScopePath, label: &ZoneId, index| {
        let exposed = historical.exposed_views_mask(label, &redact(historical, path, label));
        invalidation.invalidate(historical, exposed, index);
    };
    let historical = HistoricalViews::new(repo);

    let commit_indexes = repo
        .graph
        .commits
        .iter()
        .enumerate()
        .map(|(index, commit)| (commit.id.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    let set_indexes = repo
        .visibility_change_sets
        .iter()
        .map(|set| {
            set.anchor_commit_id
                .as_deref()
                .and_then(|commit_id| commit_indexes.get(commit_id).copied())
                .map_or(0, |commit_index| commit_index + 1)
        })
        .collect::<Vec<_>>();
    for (index, commit) in repo.graph.commits.iter().enumerate() {
        let views = historical.at_commit(index);
        for change in &commit.changes {
            invalidate_exposed(views, &change.path, &change.label, index);
        }
    }
    for (set_index, set) in repo.visibility_change_sets.iter().enumerate() {
        let (before, after) = historical.around_set(set_index);
        for change in &set.changes {
            invalidate_exposed(
                before,
                &change.path,
                &change.old_label,
                set_indexes[set_index],
            );
            invalidate_exposed(
                after,
                &change.path,
                &change.new_label,
                set_indexes[set_index],
            );
        }
    }
    for (index, commit) in repo.graph.commits.iter().enumerate() {
        let views = historical.at_commit(index);
        if let LogicalCommitOrigin::RequestMerge {
            view: origin_view,
            commits,
            ..
        } = &commit.origin
            && commits
                .iter()
                .flat_map(|native| native.changed_paths.iter())
                .any(
                    |path| match commit.changes.iter().find(|change| &change.path == path) {
                        Some(change) => {
                            !views.reads_zone(origin_view, &redact(views, path, &change.label))
                        }
                        None => should_redact(path),
                    },
                )
        {
            invalidation.invalidate_view(origin_view, index);
        }
    }

    let mut redacted_paths = BTreeSet::new();
    for (index, commit) in repo.graph.commits.iter_mut().enumerate() {
        let views = historical.at_commit(index);
        if let LogicalCommitOrigin::RequestMerge { commits, .. } = &commit.origin {
            redacted_paths.extend(
                commits
                    .iter()
                    .flat_map(|native| native.changed_paths.iter())
                    .filter(|path| should_redact(path))
                    .cloned(),
            );
        }
        for change in &mut commit.changes {
            let label = redact(views, &change.path, &change.label);
            if label != change.label {
                change.label = label;
                redacted_paths.insert(change.path.clone());
            }
        }
    }

    for (set_index, set) in repo.visibility_change_sets.iter_mut().enumerate() {
        let (before, after) = historical.around_set(set_index);
        set.changes.retain_mut(|change| {
            for (views, label) in [
                (before, &mut change.old_label),
                (after, &mut change.new_label),
            ] {
                let redacted = redact(views, &change.path, label);
                if redacted != *label {
                    *label = redacted;
                    redacted_paths.insert(change.path.clone());
                }
            }
            change.old_label != change.new_label
        });
    }

    let mut redacted_tree = LabelledTree::default();
    for step in fold_order(&repo.graph, &repo.visibility_change_sets) {
        match step {
            FoldIndex::Commit(index) => redacted_tree.apply_commit(&repo.graph.commits[index]),
            FoldIndex::Set(set_index) => {
                let set = &mut repo.visibility_change_sets[set_index];
                if let Some(transition) = &set.views {
                    let relabelled = set
                        .changes
                        .iter()
                        .map(|change| change.path.clone())
                        .collect::<BTreeSet<_>>();
                    for (path, (blob, label)) in redacted_tree.files() {
                        if !should_redact(path) || relabelled.contains(path) {
                            continue;
                        }
                        let next_label = redact(&transition.after, path, label);
                        if next_label == *label {
                            continue;
                        }
                        invalidation.invalidate(
                            &transition.after,
                            transition.after.exposed_views_mask(label, &next_label),
                            set_indexes[set_index],
                        );
                        redacted_paths.insert(path.clone());
                        set.changes.push(VisibilityChange {
                            path: path.clone(),
                            old_label: label.clone(),
                            new_label: next_label,
                            current_content: Some(blob.clone()),
                        });
                    }
                }
                redacted_tree.relabel(set);
            }
        }
    }

    for (index, commit) in repo.graph.commits.iter_mut().enumerate() {
        if let LogicalCommitOrigin::RequestMerge {
            view: origin_view,
            preserve_commits,
            ..
        } = &mut commit.origin
            && invalidation.invalidates(historical.at_commit(index), origin_view, index)
        {
            *preserve_commits = false;
        }
    }
    repo.visibility_change_sets
        .retain(|set| !set.changes.is_empty() || set.views.is_some());

    let previous_views = repo.repo_config.views();
    let history_labels = redacted_paths
        .into_iter()
        .map(|path| {
            let label = redacted_tree.files().get(&path).map_or_else(
                || redact(current, &path, &repo.policy.label(&path, previous_views)),
                |(_, label)| label.clone(),
            );
            (path, label)
        })
        .collect::<BTreeMap<_, _>>();

    let mut visibility_changes = Vec::new();
    for (path, history_label) in &history_labels {
        if changed_paths.contains(path) {
            continue;
        }
        let Some(current_content) = live_tree.get(path) else {
            continue;
        };
        let current_label = config.label_for_path(path);
        if *history_label == current_label {
            continue;
        }

        visibility_changes.push(VisibilityChange {
            path: path.clone(),
            old_label: history_label.clone(),
            new_label: current_label,
            current_content: Some(current_content.clone()),
        });
    }

    HistoryRewriteResult {
        visibility_changes,
        history_labels,
    }
}
