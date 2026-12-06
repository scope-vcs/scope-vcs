use crate::delta::{DeltaOp, is_canonical_file_path, is_reserved_workspace_path};
use scope_domain::{
    policy::ScopePath,
    repo_config::RepoConfig,
    repo_control::is_request_protected_path,
    views::{ViewId, ZoneId},
};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathRejectionReason {
    NonCanonical,
    ProtectedPath,
    OutsideView,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathRejection {
    pub path: ScopePath,
    pub reason: PathRejectionReason,
}

impl fmt::Display for PathRejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let path = &self.path;
        match self.reason {
            PathRejectionReason::NonCanonical => {
                write!(f, "{path} is not a canonical repository file path")
            }
            PathRejectionReason::ProtectedPath => {
                write!(
                    f,
                    "requests cannot change maintainer-controlled path {path}"
                )
            }
            PathRejectionReason::OutsideView => {
                write!(f, "request view cannot change path {path}")
            }
        }
    }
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

pub fn authorize_path(
    repo_config: &RepoConfig,
    view: &ViewId,
    path: &ScopePath,
    upsert: bool,
) -> Result<ZoneId, PathRejection> {
    let reject = |reason| {
        Err(PathRejection {
            path: path.clone(),
            reason,
        })
    };
    if !is_canonical_file_path(path) {
        return reject(PathRejectionReason::NonCanonical);
    }
    if is_request_protected_path(path) || is_reserved_workspace_path(path) {
        return reject(PathRejectionReason::ProtectedPath);
    }
    let zone = repo_config.label_for_path(path);
    let views = repo_config.views();
    let visible = views.reads_zone(view, &zone) && views.shows(view, path, &zone);
    let restricted_overlap =
        upsert && !views.is_full(view) && hides_descendant(repo_config, view, path);
    if !visible || restricted_overlap {
        return reject(PathRejectionReason::OutsideView);
    }
    Ok(zone)
}

pub fn authorize_op(
    repo_config: &RepoConfig,
    view: &ViewId,
    op: &DeltaOp,
) -> Result<ZoneId, PathRejection> {
    authorize_path(
        repo_config,
        view,
        op.path(),
        matches!(op, DeltaOp::Upsert { .. }),
    )
}
