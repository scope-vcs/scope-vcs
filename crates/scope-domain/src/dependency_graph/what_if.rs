use super::{
    DependencyGraph, ViewClosureMatrix,
    crossings::{anyone_count, findings_missing_from},
};
use crate::{
    dependency_analysis::{DependencyAnalysisError, DependencyFinding, dependency_scope_path},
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
        let before = self.crossing_findings(config)?;
        let after = self.crossing_findings(&after_config)?;
        Ok(VisibilityWhatIfResult {
            commit_oid: self.commit_oid.clone(),
            before_crossing_count: before.len(),
            after_crossing_count: after.len(),
            before_anyone_count: anyone_count(&before),
            after_anyone_count: anyone_count(&after),
            introduced_crossings: findings_missing_from(&after, &before),
            resolved_crossings: findings_missing_from(&before, &after),
            after_matrix: self.view_closure_matrix(&after_config, max_samples_per_cell)?,
        })
    }
}
