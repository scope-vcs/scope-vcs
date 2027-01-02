use crate::{
    FileMode,
    delta::{DeltaOp, is_canonical_file_path, is_reserved_workspace_path},
};
use scope_domain::{
    policy::ScopePath,
    repo_config::RepoConfig,
    repo_control::{
        ROOT_AGENT_INSTRUCTIONS, is_agent_context_path, is_exact_agent_context_path,
        is_request_protected_path,
    },
    views::{ViewId, ZoneId},
};
use std::fmt;

pub const MAX_FILE_PATH_BYTES: usize = 2_048;
const SHOWN_LONG_PATH_CHARS: usize = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathRejectionReason {
    NonCanonical,
    TooLong,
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
            PathRejectionReason::TooLong => {
                let start = path
                    .as_str()
                    .chars()
                    .take(SHOWN_LONG_PATH_CHARS)
                    .collect::<String>();
                write!(
                    f,
                    "a file path can be at most {MAX_FILE_PATH_BYTES} bytes, and the one starting {start} has {}; shorten its folder or file names",
                    file_path_bytes(path)
                )
            }
            PathRejectionReason::ProtectedPath if path.as_str() == ROOT_AGENT_INSTRUCTIONS => {
                write!(
                    f,
                    "requests cannot change maintainer-controlled path {path}; a full-view maintainer makes the change by pushing it straight to Scope main as an ordinary file, so leave it out of requests and other pushes"
                )
            }
            PathRejectionReason::ProtectedPath if !is_agent_context_path(path) => {
                write!(
                    f,
                    "requests cannot change maintainer-controlled path {path}; leave it out of the change and push again"
                )
            }
            PathRejectionReason::ProtectedPath if is_exact_agent_context_path(path) => {
                write!(
                    f,
                    "{path} guides coding agents, so only the repository owner can change it, by pushing it straight to Scope main in the full view as an ordinary file; ask the owner to make this change there, and leave it out of requests and other pushes"
                )
            }
            PathRejectionReason::ProtectedPath => {
                write!(
                    f,
                    "{path} nearly matches the name of a file that guides coding agents; rename it or leave it out of the change and push again"
                )
            }
            PathRejectionReason::OutsideView => {
                write!(f, "request view cannot change path {path}")
            }
        }
    }
}

fn file_path_bytes(path: &ScopePath) -> usize {
    path.as_str().trim_start_matches('/').len()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WriteTarget {
    Request,
    Main,
    FirstMain,
    FirstPrivateImport,
    OwnerMain,
}

impl WriteTarget {
    pub fn authorize_path(
        self,
        repo_config: &RepoConfig,
        view: &ViewId,
        path: &ScopePath,
        mode: Option<FileMode>,
    ) -> Result<ZoneId, PathRejection> {
        if mode.is_some() && file_path_bytes(path) > MAX_FILE_PATH_BYTES {
            return Err(PathRejection {
                path: path.clone(),
                reason: PathRejectionReason::TooLong,
            });
        }
        if self == Self::FirstPrivateImport
            && (repo_config.files.default != *repo_config.views().full_only_zone()
                || !repo_config.files.rules.is_empty())
        {
            return Err(PathRejection {
                path: path.clone(),
                reason: PathRejectionReason::OutsideView,
            });
        }
        if repo_config.views().is_full(view) && self.admits_agent_file(path, mode) {
            return Ok(repo_config.label_for_path(path));
        }
        authorize_path(repo_config, view, path, mode.is_some())
    }

    fn admits_agent_file(self, path: &ScopePath, mode: Option<FileMode>) -> bool {
        let root_edit = path.as_str() == ROOT_AGENT_INSTRUCTIONS
            && matches!(mode, None | Some(FileMode::Regular));
        let agent_file = match mode {
            Some(FileMode::Regular) => is_exact_agent_context_path(path),
            Some(FileMode::Executable | FileMode::Symlink) => {
                self == Self::FirstPrivateImport
                    && is_exact_agent_context_path(path)
                    && path
                        .folders()
                        .last()
                        .is_some_and(|parent| is_exact_agent_context_path(&parent))
            }
            None => self == Self::OwnerMain && is_agent_context_path(path),
        };
        match self {
            Self::Request => false,
            Self::Main => root_edit,
            Self::FirstMain | Self::FirstPrivateImport | Self::OwnerMain => {
                root_edit
                    || (agent_file
                        && is_canonical_file_path(path)
                        && !is_reserved_workspace_path(path))
            }
        }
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
    path.folders()
        .any(|folder| !repo_config.view_shows_path(view, &folder))
}

pub fn authorize_op(
    repo_config: &RepoConfig,
    view: &ViewId,
    op: &DeltaOp,
) -> Result<ZoneId, PathRejection> {
    let upsert = matches!(op, DeltaOp::Upsert { .. });
    authorize_path(repo_config, view, op.path(), upsert)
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
