use crate::{
    FileMode,
    delta::{DeltaOp, is_canonical_file_path, is_reserved_workspace_path},
};
use scope_domain::{
    policy::ScopePath,
    repo_config::RepoConfig,
    repo_control::{ROOT_AGENT_INSTRUCTIONS, is_request_protected_path},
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WriteTarget {
    Request,
    Main,
}

impl WriteTarget {
    pub fn authorize_path(
        self,
        repo_config: &RepoConfig,
        view: &ViewId,
        path: &ScopePath,
        mode: Option<FileMode>,
    ) -> Result<ZoneId, PathRejection> {
        if self == Self::Main
            && path.as_str() == ROOT_AGENT_INSTRUCTIONS
            && repo_config.views().is_full(view)
            && matches!(mode, None | Some(FileMode::Regular))
        {
            return Ok(repo_config.label_for_path(path));
        }
        authorize_path(repo_config, view, path, mode.is_some())
    }

    pub fn authorize_op(
        self,
        repo_config: &RepoConfig,
        view: &ViewId,
        op: &DeltaOp,
    ) -> Result<ZoneId, PathRejection> {
        let mode = match op {
            DeltaOp::Upsert { mode, .. } => Some(*mode),
            DeltaOp::Delete { .. } => None,
        };
        self.authorize_path(repo_config, view, op.path(), mode)
    }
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
    let restricted_overlap = upsert
        && (repo_config.view_hides_descendant(view, path)
            || view_hides_ancestor(repo_config, view, path));
    if !visible || restricted_overlap {
        return reject(PathRejectionReason::OutsideView);
    }
    Ok(zone)
}

fn view_hides_ancestor(repo_config: &RepoConfig, view: &ViewId, path: &ScopePath) -> bool {
    if repo_config.views().is_full(view) {
        return false;
    }
    path.as_str()
        .match_indices('/')
        .filter(|(index, _)| *index > 0)
        .any(|(index, _)| {
            ScopePath::parse(&path.as_str()[..index])
                .is_ok_and(|ancestor| !repo_config.view_shows_path(view, &ancestor))
        })
}

pub fn authorize_op(
    repo_config: &RepoConfig,
    view: &ViewId,
    op: &DeltaOp,
) -> Result<ZoneId, PathRejection> {
    WriteTarget::Request.authorize_op(repo_config, view, op)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scope_domain::repo_config::RepoConfigFileRule;

    #[test]
    fn exact_public_rule_under_default_private_rejects_restricted_upsert() {
        let public_zone = ZoneId::parse("public").unwrap();
        let private_zone = ZoneId::parse("private").unwrap();
        let public_view = ViewId::parse("public").unwrap();
        let private_view = ViewId::parse("private").unwrap();
        let mut config = RepoConfig::with_default_zone(private_zone);
        config.files.rules = vec![
            RepoConfigFileRule {
                path: "/docs".to_string(),
                zone: public_zone.clone(),
            },
            RepoConfigFileRule {
                path: "/public/**".to_string(),
                zone: public_zone,
            },
        ]
        .into();
        config.validate().unwrap();
        let docs = ScopePath::parse("/docs").unwrap();
        let public_file = ScopePath::parse("/public/guide.md").unwrap();
        assert_eq!(
            authorize_path(&config, &public_view, &docs, true)
                .unwrap_err()
                .reason,
            PathRejectionReason::OutsideView
        );
        assert!(authorize_path(&config, &public_view, &docs, false).is_ok());
        assert!(authorize_path(&config, &private_view, &docs, true).is_ok());
        assert!(authorize_path(&config, &public_view, &public_file, true).is_ok());
    }

    #[test]
    fn unicode_equivalent_ancestor_upsert_is_rejected_before_db_overlap() {
        let public_zone = ZoneId::parse("public").unwrap();
        let private_zone = ZoneId::parse("private").unwrap();
        let public_view = ViewId::parse("public").unwrap();
        let mut config = RepoConfig::with_default_zone(public_zone);
        config.files.rules = vec![RepoConfigFileRule {
            path: "/Caf\u{00e9}/private.txt".to_string(),
            zone: private_zone,
        }]
        .into();
        config.validate().unwrap();
        let decomposed = ScopePath::parse("/cafe\u{0301}").unwrap();
        assert_eq!(
            authorize_path(&config, &public_view, &decomposed, true)
                .unwrap_err()
                .reason,
            PathRejectionReason::OutsideView
        );
    }

    #[test]
    fn upsert_beneath_exact_hidden_ancestor_is_rejected_by_policy_alone() {
        let public_zone = ZoneId::parse("public").unwrap();
        let private_zone = ZoneId::parse("private").unwrap();
        let public_view = ViewId::parse("public").unwrap();
        let private_view = ViewId::parse("private").unwrap();
        let mut config = RepoConfig::with_default_zone(public_zone);
        config.files.rules = vec![RepoConfigFileRule {
            path: "/docs".to_string(),
            zone: private_zone,
        }]
        .into();
        config.validate().unwrap();
        let child = ScopePath::parse("/docs/probe.txt").unwrap();
        let deep = ScopePath::parse("/docs/sub/probe.txt").unwrap();
        assert_eq!(
            authorize_path(&config, &public_view, &child, true)
                .unwrap_err()
                .reason,
            PathRejectionReason::OutsideView
        );
        assert_eq!(
            authorize_path(&config, &public_view, &deep, true)
                .unwrap_err()
                .reason,
            PathRejectionReason::OutsideView
        );
        assert!(authorize_path(&config, &public_view, &child, false).is_ok());
        assert!(authorize_path(&config, &private_view, &child, true).is_ok());
    }
}
