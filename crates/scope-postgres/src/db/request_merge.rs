use crate::error::PostgresError;
use scope_domain::requests::StoppedAutoMergeIntent;

mod evidence;
mod native;
mod steps;
pub use native::{MergerView, NativeRequestMergeCommand, NativeRequestMergeMutation};
use steps::{LockedMerge, MergeClaim, MergeLanding};

#[derive(Clone, Debug)]
pub struct ExpectedRequestAutoMerge {
    pub intent_id: String,
    pub revision_id: String,
    pub head_oid: String,
    pub claim_token: String,
    pub fulfilled_event_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpectedRequestMergeEvidence {
    pub revision_id: String,
    pub base_version: u64,
    pub evaluation: Option<ExpectedRequestCheckEvaluation>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpectedRequestCheckEvaluation {
    pub evaluation_id: String,
    pub tested_oid: String,
    pub github: Option<ExpectedGitHubCheckRead>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpectedGitHubCheckRead {
    pub github_repository_id: u64,
    pub applied_read: u64,
}

#[derive(Debug)]
pub struct RejectedMerge {
    pub error: PostgresError,
    pub auto_merge_stop: Option<StoppedAutoMergeIntent>,
}

impl<E> From<E> for RejectedMerge
where
    PostgresError: From<E>,
{
    fn from(error: E) -> Self {
        Self {
            error: error.into(),
            auto_merge_stop: None,
        }
    }
}

impl RejectedMerge {
    pub(super) fn after_auto_merge_stop(
        error: PostgresError,
        stop: StoppedAutoMergeIntent,
    ) -> Self {
        Self {
            error,
            auto_merge_stop: Some(stop),
        }
    }
}
