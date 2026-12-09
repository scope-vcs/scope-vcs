use super::{ExpectedRequestAutoMerge, ExpectedRequestMergeEvidence};

mod outcomes;
pub use outcomes::RejectedMerge;

mod evidence;
mod landed;
mod native;
mod steps;
pub use native::{NativeRequestMergeCommand, NativeRequestMergeMutation};
use steps::{LockedMerge, MergeClaim, MergeLanding};

#[cfg(test)]
pub(super) use landed::complete_landed_requests;
pub use landed::{LandedRequestCandidate, LandedRequestCompletion, MainContains};
pub(super) use landed::{land_request_merged_on_github, latest_main_advance};
