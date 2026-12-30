use super::{Request, RequestViewer, request_policy};
use crate::views::{ViewId, Views};

pub fn request_readable_in_git(
    request: &Request,
    viewer: RequestViewer<'_>,
    views: &Views,
    view: &ViewId,
) -> bool {
    request.branch_name().is_some()
        && request_policy(request, viewer, views).change_visible
        && views.may_read_view(view, &request.view)
}
