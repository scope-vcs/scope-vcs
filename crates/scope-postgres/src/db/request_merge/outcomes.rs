use super::{MergeRequestContentMutation, evidence};
use crate::error::PostgresError;
use scope_domain::requests::StoppedAutoMergeIntent;

pub(super) struct RejectedMerge {
    pub(super) error: PostgresError,
    pub(super) auto_merge_stop: Option<StoppedAutoMergeIntent>,
}

pub(super) struct LandedMerge {
    pub(super) mutation: MergeRequestContentMutation,
    pub(super) checks: evidence::LockedMergeChecks,
    pub(super) stopped_auto_merges: Vec<StoppedAutoMergeIntent>,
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
