use crate::error::ApiError;
use scope_domain::{
    policy::ScopePath,
    repo_config::RepoConfig,
    views::{ViewId, ZoneId},
};
use scope_vcs::{DeltaOp, RequestRejectionReason, RequestScope};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const MAX_OPS: usize = 100_000;

pub(super) type ZoneOps = BTreeMap<ZoneId, Vec<DeltaOp>>;

pub(super) fn zone_ops(
    repo_config: &RepoConfig,
    view: &ViewId,
    ops: &[DeltaOp],
) -> Result<ZoneOps, ApiError> {
    if ops.is_empty() {
        return Err(ApiError::bad_request(
            "a change needs at least one operation",
        ));
    }
    if ops.len() > MAX_OPS {
        return Err(ApiError::payload_too_large(format!(
            "a change can carry at most {MAX_OPS} operations"
        )));
    }
    let mut seen = BTreeSet::new();
    let mut grouped = ZoneOps::new();
    for op in ops {
        let path = op.path();
        if path == &ScopePath::root() {
            return Err(ApiError::bad_request(
                "the repository root is not a file path",
            ));
        }
        if !seen.insert(path) {
            return Err(ApiError::bad_request(format!(
                "path {path} appears more than once in this change"
            )));
        }
        let zone = repo_config.label_for_path(path);
        let scope = RequestScope {
            repo_config,
            view,
            zone: &zone,
        };
        scope.check_path(path).map_err(ApiError::bad_request)?;
        if !repo_config.view_shows_path(view, path) {
            return Err(ApiError::bad_request(scope_vcs::RequestPathRejection {
                path: path.clone(),
                reason: RequestRejectionReason::OutsideView,
            }));
        }
        grouped.entry(zone).or_default().push(op.clone());
    }
    Ok(grouped
        .into_iter()
        .map(|(zone, ops)| (zone, scope_vcs::ZoneDelta::sorted_ops(ops)))
        .collect())
}
