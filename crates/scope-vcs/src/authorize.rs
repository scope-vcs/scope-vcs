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
    let lower = path.as_str().to_lowercase();
    let prefix = format!("{lower}/");
    let views = repo_config.views();
    let default_hidden = !views.reads_zone(view, &repo_config.files.default);
    let covered_recursively = default_hidden
        && repo_config.files.rules.iter().any(|rule| {
            let Some(base) = rule.path.strip_suffix("/**") else {
                return false;
            };
            views.reads_zone(view, &rule.zone)
                && ScopePath::parse(base).is_ok_and(|parsed| {
                    let base = parsed.as_str().to_lowercase();
                    lower == base || lower.starts_with(&format!("{base}/"))
                })
        });
    let explicit_hidden = repo_config.files.rules.iter().any(|rule| {
        let base = rule.path.strip_suffix("/**").unwrap_or(&rule.path);
        !views.reads_zone(view, &rule.zone)
            && ScopePath::parse(base)
                .is_ok_and(|parsed| parsed.as_str().to_lowercase().starts_with(&prefix))
    });
    explicit_hidden || (default_hidden && !covered_recursively)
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
        ];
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
}
