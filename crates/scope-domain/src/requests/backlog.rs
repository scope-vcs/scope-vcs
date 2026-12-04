use super::{
    RequestListPredicate, RequestQueueSection, RequestState, RequestViewer,
    lifecycle::{RequestCloseSubject, ensure_close_allowed},
    request_list_predicate,
};
use crate::views::Views;

pub const REQUEST_BACKLOG_HIDDEN_QUEUE_SECTION: RequestQueueSection = RequestQueueSection::SetAside;

pub fn request_backlog_predicate<'a>(
    viewer: &RequestViewer<'a>,
    views: &Views,
) -> RequestListPredicate<'a> {
    RequestListPredicate::All(vec![
        request_list_predicate(viewer.access.clone(), viewer.user_id, views),
        RequestListPredicate::Asked,
        RequestListPredicate::Unsubmitted,
    ])
}

pub fn backlog_request_closable(
    worker_user_id: Option<&str>,
    asker_user_id: Option<&str>,
    viewer: &RequestViewer<'_>,
) -> bool {
    viewer.user_id.is_some_and(|viewer_user_id| {
        ensure_close_allowed(
            RequestCloseSubject {
                state: RequestState::Asked,
                actor_is_author: worker_user_id == Some(viewer_user_id)
                    || asker_user_id == Some(viewer_user_id),
            },
            viewer.access.is_maintainer(),
        )
        .is_ok()
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RequestBacklogWorking {
    #[default]
    Anyone,
    Nobody,
    Me,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RequestBacklogSort {
    #[default]
    Oldest,
    Newest,
}

#[cfg(test)]
mod tests;
