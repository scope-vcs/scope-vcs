use super::{HeadGitFacts, persist_reopen};
use crate::use_cases::request_test_fixtures::{
    close_submitted_request, public_start_input, public_upload_input, seeded,
};
use scope_domain::requests::{ReopenRequestInput, Request, RequestActorRole, RequestState};
use scope_domain::views::ViewId;
use scope_postgres::error::PostgresErrorKind;

fn reopen(request: &Request, actor: &str, event_id: &str) -> (ReopenRequestInput, HeadGitFacts) {
    (
        ReopenRequestInput {
            request_id: request.id.clone(),
            actor_user_id: actor.into(),
            event_id: event_id.into(),
            now_unix: 8,
        },
        HeadGitFacts {
            head_oid: request.head_oid().map(str::to_string),
            base_version: request.change.as_ref().map(|change| change.base_version),
            head_readable: true,
            ..HeadGitFacts::default()
        },
    )
}

#[tokio::test]
async fn reopen_rechecks_visibility_after_the_closing_author_loses_membership() {
    let state = seeded(true);
    let store = state.metadata.requests();
    store
        .start_request(scope_domain::requests::StartRequestInput {
            author_role: RequestActorRole::Member,
            author_view: ViewId::parse("private").unwrap(),
            view: ViewId::parse("private").unwrap(),
            ..public_start_input()
        })
        .await
        .unwrap();
    store
        .record_working_request_upload(public_upload_input())
        .await
        .unwrap();
    let closed = close_submitted_request(&store, "user_public").await;
    let (input, git) = reopen(&closed, "user_public", "event_reopened");
    state
        .metadata
        .repositories()
        .remove_repository_member("owner", "repo", "user_owner", "user_public", 7)
        .await
        .unwrap();

    let error = persist_reopen(&store, input, git).await.unwrap_err();
    assert_eq!(error.kind, PostgresErrorKind::NotFound);
    assert_eq!(
        store
            .request_by_id(&closed.id)
            .await
            .unwrap()
            .unwrap()
            .state(),
        RequestState::Closed,
    );
}
