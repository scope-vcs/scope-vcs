use super::{
    DependencyGraph, ViewClosureMatrix,
    crossings::{CrossingRule, MAX_DEPENDENCY_FINDINGS, intern, ordered_findings},
    pairs::FilePairs,
};
use crate::{
    dependency_analysis::{
        DependencyAnalysisError, DependencyCrossingSeverity, DependencyFinding, LabeledPath,
        dependency_scope_path,
    },
    repo_config::{RepoConfig, RepoConfigFileRule},
    repo_control::is_repo_control_pattern,
    views::ViewId,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct VisibilityMove {
    pub path: String,
    pub target_view: ViewId,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct VisibilityWhatIfResult {
    pub commit_oid: String,
    pub before_crossing_count: usize,
    pub after_crossing_count: usize,
    pub before_anyone_count: usize,
    pub after_anyone_count: usize,
    pub introduced_crossing_count: usize,
    pub resolved_crossing_count: usize,
    pub introduced_crossings: Vec<DependencyFinding>,
    pub resolved_crossings: Vec<DependencyFinding>,
    pub after_matrix: ViewClosureMatrix,
}

impl DependencyGraph {
    pub fn simulate_visibility_what_if(
        &self,
        config: &RepoConfig,
        moves: &[VisibilityMove],
        max_samples_per_cell: usize,
    ) -> Result<VisibilityWhatIfResult, DependencyAnalysisError> {
        let mut after_config = config.clone();
        for visibility_move in moves {
            if config.views().get(&visibility_move.target_view).is_none() {
                return Err(DependencyAnalysisError::UnknownView(
                    visibility_move.target_view.clone(),
                ));
            }
            let scope_path = dependency_scope_path(&visibility_move.path)?;
            if is_repo_control_pattern(scope_path.as_str()) {
                return Err(DependencyAnalysisError::InvalidPath(
                    visibility_move.path.clone(),
                ));
            }
            after_config.files.rules.push(RepoConfigFileRule {
                path: scope_path.as_str().to_string(),
                view: visibility_move.target_view.clone(),
            });
        }
        let crossing = CrossingRule::new(config.views());
        let mut labels = Vec::<(LabeledPath, LabeledPath)>::new();
        let pairs = FilePairs::new(&[self], |path| {
            Ok::<_, DependencyAnalysisError>(intern(
                &mut labels,
                (
                    LabeledPath::new(config, path)?,
                    LabeledPath::new(&after_config, path)?,
                ),
            ))
        })?;
        let change = |source: usize, target: usize| {
            let (source_before, source_after) = &labels[source];
            let (target_before, target_after) = &labels[target];
            let before = crossing.severity(source_before, target_before);
            let after = crossing.severity(source_after, target_after);
            let unchanged = source_before == source_after && target_before == target_after;
            CrossingChange {
                before,
                after,
                introduced: after.filter(|_| !(unchanged && before.is_some())),
                resolved: before.filter(|_| !(unchanged && after.is_some())),
            }
        };
        let mut counts = WhatIfCounts::default();
        pairs.for_each_source(|source, targets| {
            for target in targets {
                counts.add(change(pairs.class(source), target.class), target.count);
            }
        });
        let finding = |source: usize, target: usize, after: bool| {
            let label = |path: usize| {
                let (before, after_label) = &labels[pairs.class(path)];
                if after { after_label } else { before }
            };
            crossing.finding(&pairs, (source, label(source)), (target, label(target)))
        };
        Ok(VisibilityWhatIfResult {
            commit_oid: self.commit_oid.clone(),
            before_crossing_count: counts.before,
            after_crossing_count: counts.after,
            before_anyone_count: counts.before_anyone,
            after_anyone_count: counts.after_anyone,
            introduced_crossing_count: counts.introduced,
            resolved_crossing_count: counts.resolved,
            introduced_crossings: ordered_findings(
                &pairs,
                |source, target, _| change(source, target).introduced,
                MAX_DEPENDENCY_FINDINGS,
                |source, target| finding(source, target, true),
            ),
            resolved_crossings: ordered_findings(
                &pairs,
                |source, target, _| change(source, target).resolved,
                MAX_DEPENDENCY_FINDINGS,
                |source, target| finding(source, target, false),
            ),
            after_matrix: self.view_closure_matrix(&after_config, max_samples_per_cell)?,
        })
    }
}

struct CrossingChange {
    before: Option<DependencyCrossingSeverity>,
    after: Option<DependencyCrossingSeverity>,
    introduced: Option<DependencyCrossingSeverity>,
    resolved: Option<DependencyCrossingSeverity>,
}

#[derive(Default)]
struct WhatIfCounts {
    before: usize,
    after: usize,
    before_anyone: usize,
    after_anyone: usize,
    introduced: usize,
    resolved: usize,
}

impl WhatIfCounts {
    fn add(&mut self, change: CrossingChange, count: usize) {
        let anyone = |severity: Option<DependencyCrossingSeverity>| {
            usize::from(severity == Some(DependencyCrossingSeverity::Anyone)) * count
        };
        self.before += usize::from(change.before.is_some()) * count;
        self.after += usize::from(change.after.is_some()) * count;
        self.before_anyone += anyone(change.before);
        self.after_anyone += anyone(change.after);
        self.introduced += usize::from(change.introduced.is_some()) * count;
        self.resolved += usize::from(change.resolved.is_some()) * count;
    }
}
