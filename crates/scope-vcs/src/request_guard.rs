use crate::delta::DeltaOp;
use scope_domain::{
    policy::ScopePath,
    repo_config::RepoConfig,
    repo_control::is_request_protected_path,
    views::{ViewId, ZoneId},
};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestRejectionReason {
    ProtectedPath,
    OutsideView,
    ZoneMismatch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestPathRejection {
    pub path: ScopePath,
    pub reason: RequestRejectionReason,
}

impl fmt::Display for RequestPathRejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = match self.reason {
            RequestRejectionReason::ProtectedPath => {
                "requests cannot change maintainer-controlled path"
            }
            RequestRejectionReason::OutsideView => "request view cannot change path",
            RequestRejectionReason::ZoneMismatch => {
                "request change targets the wrong zone for path"
            }
        };
        write!(f, "{reason} {}", self.path)
    }
}

pub struct RequestScope<'a> {
    pub repo_config: &'a RepoConfig,
    pub view: &'a ViewId,
    pub zone: &'a ZoneId,
}

impl RequestScope<'_> {
    pub fn check_path(&self, path: &ScopePath) -> Result<(), RequestPathRejection> {
        let reject = |reason| {
            Err(RequestPathRejection {
                path: path.clone(),
                reason,
            })
        };
        if is_request_protected_path(path) {
            return reject(RequestRejectionReason::ProtectedPath);
        }
        let owner = self.repo_config.label_for_path(path);
        if !self.repo_config.views().reads_zone(self.view, &owner) {
            return reject(RequestRejectionReason::OutsideView);
        }
        if &owner != self.zone {
            return reject(RequestRejectionReason::ZoneMismatch);
        }
        Ok(())
    }

    pub fn check_ops(&self, ops: &[DeltaOp]) -> Result<(), RequestPathRejection> {
        ops.iter().try_for_each(|op| self.check_path(op.path()))
    }
}
