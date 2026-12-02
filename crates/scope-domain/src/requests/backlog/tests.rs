use super::*;
use crate::{
    repository::access::{RepositoryAccess, RepositoryActor},
    requests::{
        Request,
        fixtures::{access, actor_views, asked_request, working_request},
    },
    views::ViewId,
};

fn maintainer(user_id: &'static str) -> RequestViewer<'static> {
    RequestViewer::new(
        access(RepositoryActor::Member, ViewId::private(), true),
        Some(user_id),
        false,
    )
}

fn visitor() -> RequestViewer<'static> {
    RequestViewer::new(
        RepositoryAccess::anonymous(&crate::views::Views::builtin()),
        None,
        false,
    )
}

fn backlogged(request: &Request, viewer: &RequestViewer<'_>) -> bool {
    request_backlog_predicate(viewer, actor_views()).matches(request, viewer.is_invitee)
}

#[test]
fn the_backlog_holds_asked_requests_a_viewer_reads_until_review_or_an_end() {
    let untaken = asked_request();
    let mut taken = untaken.clone();
    taken.author_user_id = Some("priya".to_string());
    let mut pushed_draft = taken.clone();
    let mut change = crate::requests::RequestChange::on_main("login-timeout".to_string(), "base");
    change.pushed_at_unix = Some(12);
    pushed_draft.change = Some(change);
    for (state, request) in [
        ("untaken", &untaken),
        ("taken", &taken),
        ("pushed draft", &pushed_draft),
    ] {
        for viewer in [visitor(), maintainer("dana"), maintainer("priya")] {
            assert!(backlogged(request, &viewer), "{state} {:?}", viewer.user_id);
        }
    }

    let mut submitted = pushed_draft;
    submitted.lifecycle.submitted_at_unix = Some(13);
    let mut merged = submitted.clone();
    merged.lifecycle.merged_at_unix = Some(14);
    let mut closed = untaken.clone();
    closed.lifecycle.closed_at_unix = Some(13);
    let mut without_ask = working_request();
    without_ask.author_user_id = Some("priya".to_string());
    for (state, request) in [
        ("submitted", &submitted),
        ("merged", &merged),
        ("closed", &closed),
        ("without an ask", &without_ask),
    ] {
        assert!(!backlogged(request, &maintainer("priya")), "{state}");
    }

    let mut private = untaken;
    private.view = ViewId::private();
    assert!(backlogged(&private, &maintainer("dana")));
    assert!(!backlogged(&private, &visitor()));
}

#[test]
fn a_backlog_request_closes_for_maintainers_and_its_worker() {
    let member = maintainer("dana");
    let public = RequestViewer::new(
        RepositoryAccess::anonymous(&crate::views::Views::builtin()),
        Some("priya"),
        false,
    );
    assert!(backlog_request_closable(None, None, &member));
    assert!(backlog_request_closable(Some("priya"), None, &member));
    assert!(backlog_request_closable(Some("priya"), None, &public));
    assert!(backlog_request_closable(None, Some("priya"), &public));
    assert!(!backlog_request_closable(
        Some("dana"),
        Some("dana"),
        &public
    ));
    assert!(!backlog_request_closable(None, None, &public));
    assert!(!backlog_request_closable(None, Some("priya"), &visitor()));
}
