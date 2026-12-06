use crate::error::ApiError;
use scope_domain::{
    repo_config::RepoConfig,
    views::{ViewId, ZoneId},
};
use scope_vcs::{DeltaOp, ZoneDelta, authorize_op};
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
        let zone = authorize_op(repo_config, view, op).map_err(ApiError::bad_request)?;
        if !seen.insert(op.path()) {
            return Err(ApiError::bad_request(format!(
                "path {} appears more than once in this change",
                op.path()
            )));
        }
        grouped.entry(zone).or_default().push(op.clone());
    }
    Ok(grouped
        .into_iter()
        .map(|(zone, ops)| (zone, ZoneDelta::sorted_ops(ops)))
        .collect())
}
