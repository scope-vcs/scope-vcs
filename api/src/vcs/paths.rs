use crate::error::ApiError;
use scope_domain::{
    policy::ScopePath,
    repo_config::RepoConfig,
    repo_control::is_request_protected_path,
    views::{ViewId, ZoneId},
};
use scope_vcs::{
    DeltaOp, RequestPathRejection, RequestRejectionReason, ZoneDelta, is_canonical_file_path,
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const MAX_OPS: usize = 100_000;

pub(super) type ZoneOps = BTreeMap<ZoneId, Vec<DeltaOp>>;

const WORKSPACE_MARKER_PATH: &str = "/.scope-workspace.json";

fn is_reserved_workspace_path(path: &ScopePath) -> bool {
    let lower = path.as_str().to_ascii_lowercase();
    lower == WORKSPACE_MARKER_PATH || lower.starts_with("/.scope-workspace.json/")
}

fn rejection(path: &ScopePath, reason: RequestRejectionReason) -> ApiError {
    ApiError::bad_request(RequestPathRejection {
        path: path.clone(),
        reason,
    })
}

fn hides_descendant(repo_config: &RepoConfig, view: &ViewId, path: &ScopePath) -> bool {
    let prefix = format!("{}/", path.as_str().to_lowercase());
    let views = repo_config.views();
    repo_config.files.rules.iter().any(|rule| {
        let base = rule.path.strip_suffix("/**").unwrap_or(&rule.path);
        !views.reads_zone(view, &rule.zone)
            && ScopePath::parse(base)
                .is_ok_and(|parsed| parsed.as_str().to_lowercase().starts_with(&prefix))
    })
}

fn authorized_zone(
    repo_config: &RepoConfig,
    view: &ViewId,
    op: &DeltaOp,
) -> Result<ZoneId, ApiError> {
    let path = op.path();
    if !is_canonical_file_path(path) {
        return Err(ApiError::bad_request(format!(
            "{path} is not a canonical repository file path"
        )));
    }
    if is_request_protected_path(path) || is_reserved_workspace_path(path) {
        return Err(rejection(path, RequestRejectionReason::ProtectedPath));
    }
    let zone = repo_config.label_for_path(path);
    let views = repo_config.views();
    let visible = views.reads_zone(view, &zone) && views.shows(view, path, &zone);
    let restricted_overlap = !views.is_full(view)
        && matches!(op, DeltaOp::Upsert { .. })
        && hides_descendant(repo_config, view, path);
    if !visible || restricted_overlap {
        return Err(rejection(path, RequestRejectionReason::OutsideView));
    }
    Ok(zone)
}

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
        let zone = authorized_zone(repo_config, view, op)?;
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
