use crate::{repository::access::RepositoryAccess, views::Views};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestCheckReviewer {
    _authorized: (),
}

impl RequestCheckReviewer {
    pub fn for_actor(access: &RepositoryAccess, views: &Views) -> Option<Self> {
        Self::may_review(access, views).then_some(Self { _authorized: () })
    }

    pub fn may_review(access: &RepositoryAccess, views: &Views) -> bool {
        access.is_maintainer() && access.reads_full_view(views)
    }

    pub fn refusal(access: &RepositoryAccess, views: &Views) -> &'static str {
        if !access.is_maintainer() {
            "repo maintainer required"
        } else if !access.reads_full_view(views) {
            "approving CI needs a maintainer who reads the full view"
        } else {
            "CI may be approved"
        }
    }
}
