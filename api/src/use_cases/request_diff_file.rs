use scope_domain::requests::RequestDiscussionAnchor;

pub(crate) const MAX_RENDERED_TEXT_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug)]
pub(crate) enum RequestDiffRange {
    Request,
    Push,
    Commit(String),
}

impl RequestDiffRange {
    pub(crate) fn of_anchor(anchor: &RequestDiscussionAnchor) -> Self {
        anchor
            .commit_oid
            .clone()
            .map_or(Self::Request, Self::Commit)
    }
}
