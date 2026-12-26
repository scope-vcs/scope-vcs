use super::repo_events::{next_application_event, subscribe};
use super::*;
use crate::repo_events::{
    RepoChangeEvent, RepoChangeKind, RepoChangeReason, repo_event, repository_change_event,
    request_timeline_change_event, unix_now_ms,
};
use scope_domain::requests::RequestLifecycle;
use std::sync::atomic::{AtomicUsize, Ordering};
use tracing::instrument::WithSubscriber as _;
use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

struct Fixture {
    state: AppState,
    since: u64,
    full_member: String,
    public_member: String,
    invitee: String,
    author: String,
    published_attachment: String,
    unpublished_attachment: String,
}

async fn fixture() -> Fixture {
    let state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let member = |subject, handle, email, view_id| {
        let permissions = RepositoryMemberPermissions {
            view: view(view_id),
            ..member_permissions(true, false)
        };
        add_test_member(&state, (subject, handle, email), permissions)
    };
    let full_member = member("user_full", "full", "full@example.com", "private").await;
    let public_member = member("user_public", "public", "public@example.com", "public").await;
    let invitee_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", "user_invitee");
    let author_id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", "user_author");
    for (id, handle, email) in [
        (&invitee_id, "invitee", "invitee@example.com"),
        (&author_id, "author", "author@example.com"),
    ] {
        insert_test_user(&state, test_user(id, handle, email)).await;
    }

    requests::create_owner_request(&state, "req_private", HEAD).await;
    for id in ["req_media", "req_draft"] {
        requests::create_public_request(&state, id, test_owner_id(), HEAD).await;
    }
    requests::create_public_request(&state, "req_authored", author_id, HEAD).await;
    requests::open_asked_request(&state).await;
    set_submitted(&state, "req_media", Some(4)).await;
    state
        .put(
            "/v1/repos/owner/repo/requests/req_draft/invitees",
            &bearer_header(),
            r#"{"handle":"invitee"}"#,
        )
        .ok()
        .await;
    let published_attachment = request_attachments::prepare(&state, "published").await;
    request_attachments::finish(&state, &published_attachment).await;
    request_attachments::validate_source(&state, &published_attachment.attachment.id).await;
    let published_attachment = published_attachment.attachment.id;
    state
        .patch(
            "/v1/repos/owner/repo/requests/req_media",
            &bearer_header(),
            serde_json::json!({
                "description_markdown": format!("![photo](/request-attachments/{published_attachment})"),
                "expected_description_markdown": "",
            }),
        )
        .ok()
        .await;
    let unpublished_attachment = request_attachments::prepare(&state, "unpublished").await;
    state.repo_events.notifications_lost();
    Fixture {
        since: unix_now_ms() + 5_000,
        state,
        full_member,
        public_member,
        invitee: bearer_header_for("user_invitee", "invitee@example.com"),
        author: bearer_header_for("user_author", "author@example.com"),
        published_attachment,
        unpublished_attachment: unpublished_attachment.attachment.id,
    }
}

async fn set_submitted(state: &AppState, request_id: &str, submitted_at_unix: Option<u64>) {
    state
        .metadata
        .requests()
        .mutate_request_for_tests(request_id, |request| {
            request.lifecycle = RequestLifecycle {
                submitted_at_unix,
                ..request.lifecycle.clone()
            };
            request.updated_at_unix = request.updated_at_unix.max(4);
        })
        .await
        .unwrap();
}

fn repository(reason: RepoChangeReason) -> RepoChangeEvent {
    repository_change_event(&test_repo_incarnation(), 7, reason)
}

fn request_state(request_id: &str, view_id: &str) -> RepoChangeEvent {
    let kind = RepoChangeKind::RequestStateChanged {
        request_id: request_id.to_string(),
        view: view(view_id).into(),
    };
    repo_event(&test_repo_incarnation(), 0, kind)
}

fn timeline(request_id: &str, view_id: &str, position: u64) -> RepoChangeEvent {
    request_timeline_change_event(
        &test_repo_incarnation(),
        request_id.to_string(),
        "discussion".to_string(),
        position,
        view(view_id),
    )
}

fn attachment(request_id: &str, attachment_id: &str, view_id: &str) -> RepoChangeEvent {
    let kind = RepoChangeKind::RequestAttachmentChanged {
        request_id: request_id.to_string(),
        attachment_id: attachment_id.to_string(),
        view: view(view_id).into(),
    };
    repo_event(&test_repo_incarnation(), 0, kind)
}

async fn reconnect(
    state: &AppState,
    bearer: Option<&str>,
    since: u64,
) -> (Vec<String>, axum::body::BodyDataStream) {
    let mut stream = state
        .get(format!("/v1/repos/owner/repo/events?since={since}"), bearer)
        .expect_status(StatusCode::OK)
        .await
        .into_body()
        .into_data_stream();
    let mut replayed = Vec::new();
    loop {
        let event = next_application_event(&mut stream).await;
        if event.contains(r#""kind":{"Synced""#) {
            return (replayed, stream);
        }
        replayed.push(event);
    }
}

#[tokio::test]
async fn a_reconnected_viewer_gets_exactly_what_their_open_stream_would_have_shown() {
    let fixture = fixture().await;
    let state = &fixture.state;
    let owner = bearer_header();
    let [published, unpublished] = [
        fixture.published_attachment.as_str(),
        fixture.unpublished_attachment.as_str(),
    ];
    let viewers = [
        (
            Some(&owner),
            vec!["req_private", "req_draft", published, unpublished],
        ),
        (Some(&fixture.full_member), vec!["req_private", published]),
        (Some(&fixture.public_member), vec![published]),
        (Some(&fixture.invitee), vec!["req_draft", published]),
        (Some(&fixture.author), vec!["req_authored", published]),
        (None, vec![published]),
    ];
    let mut open = Vec::new();
    for (bearer, _) in &viewers {
        open.push(subscribe(state, bearer.map(String::as_str)).await);
    }

    let mut events = RepoChangeReason::ALL
        .iter()
        .map(|reason| repository(*reason))
        .collect::<Vec<_>>();
    for view_id in ["public", "private"] {
        for id in [
            "req_private",
            "req_media",
            "req_draft",
            "req_authored",
            "req_asked",
            "req_missing",
        ] {
            events.push(request_state(id, view_id));
            events.push(timeline(id, view_id, 1));
        }
        for reason in [
            RepoChangeReason::RequestRevised,
            RepoChangeReason::RequestClosed,
        ] {
            let kind = RepoChangeKind::RepositoryChanged {
                reason: reason.as_str().to_string(),
                request_view: Some(view(view_id).into()),
            };
            events.push(repo_event(&test_repo_incarnation(), 0, kind));
        }
        for id in ["req_media", "req_draft"] {
            for attachment_id in [published, unpublished, "attachment_missing"] {
                events.push(attachment(id, attachment_id, view_id));
            }
        }
    }
    for personal_user_id in [None, Some(test_owner_id())] {
        events.extend(
            [
                RepoChangeKind::HomeInvalidated {
                    personal_user_id: personal_user_id.clone(),
                },
                RepoChangeKind::ThemeInvalidated { personal_user_id },
            ]
            .map(|kind| repo_event(&test_repo_incarnation(), 3, kind)),
        );
    }
    events.extend(
        [
            RepoChangeKind::DependenciesChanged,
            RepoChangeKind::GitHubWorkflowRunsChanged,
            RepoChangeKind::GitHubWorkflowRunsExpired,
            RepoChangeKind::GitHubWorkflowRunChanged { github_run_id: 9 },
        ]
        .map(|kind| repo_event(&test_repo_incarnation(), 3, kind)),
    );
    events.push(repository(RepoChangeReason::PushReceived));
    events.push(request_state("req_media", "public"));
    events.push(timeline("req_media", "public", 3));
    for event in events {
        state.repo_events.publish_event(event);
    }

    for ((bearer, shown), mut open) in viewers.into_iter().zip(open) {
        let (replayed, _) = reconnect(state, bearer.map(String::as_str), fixture.since).await;
        let mut live = Vec::new();
        for _ in &replayed {
            live.push(next_application_event(&mut open).await);
        }
        assert_eq!(replayed, live);
        assert!(!live.concat().contains("request_view"), "{live:?}");
        assert!(
            live.last()
                .is_some_and(|event| event.contains(r#""through_position":3"#)),
            "{live:?}"
        );
        for id in [
            "req_private",
            "req_draft",
            "req_authored",
            published,
            unpublished,
        ] {
            assert_eq!(
                replayed.iter().any(|event| event.contains(id)),
                shown.contains(&id),
                "{id} for {shown:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_replay_withholds_what_was_hidden_before_or_during_it_and_still_signals_a_refresh() {
    for during_the_replay in [false, true] {
        for hidden in ["req_private", "req_media", "req_draft"] {
            let fixture = fixture().await;
            let state = &fixture.state;
            for event in [
                request_state("req_private", "private"),
                request_state("req_media", "public"),
                request_state("req_draft", "public"),
                attachment("req_media", &fixture.published_attachment, "public"),
            ] {
                state.repo_events.publish_event(event);
            }
            let bearer = match hidden {
                "req_private" => Some(fixture.full_member.clone()),
                "req_draft" => Some(fixture.invitee.clone()),
                _ => None,
            };
            let shown = reconnect(state, bearer.as_deref(), fixture.since).await.0;
            assert!(shown.concat().contains(hidden), "{shown:?}");
            assert!(!shown.concat().contains("repo-changed"), "{shown:?}");

            let hide = async {
                let reason = match hidden {
                    "req_private" => {
                        mutate_test_repo(state, |repo| repo.collaboration.members.clear()).await;
                        RepoChangeReason::MemberRemoved
                    }
                    "req_draft" => {
                        let removal = scope_postgres::db::RemoveRequestInviteeCommand {
                            request_id: hidden.to_string(),
                            actor_user_id: test_owner_id(),
                            target_handle: "invitee".to_string(),
                        };
                        let requests = state.metadata.requests();
                        requests.remove_request_invitee(removal).await.unwrap();
                        RepoChangeReason::RequestInviteeRemoved
                    }
                    _ => {
                        set_submitted(state, hidden, None).await;
                        RepoChangeReason::RequestDeleted
                    }
                };
                state.repo_events.publish_event(repository(reason));
            };
            let received = if during_the_replay {
                let held = state
                    .metadata
                    .admin()
                    .hold_request_attachment_reads_for_tests()
                    .await
                    .unwrap();
                let (replay_state, since) = (state.clone(), fixture.since);
                let replay = tokio::spawn(async move {
                    reconnect(&replay_state, bearer.as_deref(), since).await
                });
                held.wait_for_waiter().await.unwrap();
                hide.await;
                held.commit().await.unwrap();
                let (mut received, mut stream) = replay.await.unwrap();
                assert!(received.concat().contains("Lagged"), "{received:?}");
                assert_eq!(received.len(), 1);
                received.push(next_application_event(&mut stream).await);
                received
            } else {
                hide.await;
                reconnect(state, bearer.as_deref(), fixture.since).await.0
            };
            let received = received.concat();
            assert!(!received.contains(hidden), "{received}");
            assert!(received.contains("repo-changed"), "{received}");
        }
    }
}

pub(super) struct StatementCounter(pub(super) Arc<AtomicUsize>);

impl<S: tracing::Subscriber> Layer<S> for StatementCounter {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        let mut opens_connection = OpensConnection(false);
        event.record(&mut opens_connection);
        if event.metadata().target() == "sqlx::query" && !opens_connection.0 {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
}

struct OpensConnection(bool);

impl tracing::field::Visit for OpensConnection {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0 |=
            field.name() == "summary" && format!("{value:?}").starts_with("\"SET search_path = ");
    }
}

#[tokio::test]
async fn a_replay_runs_the_same_number_of_statements_however_much_was_missed() {
    let fixture = fixture().await;
    let state = &fixture.state;
    let mut costs = Vec::new();
    for missed in [1, 40] {
        for index in 0..missed {
            for event in [
                repository(RepoChangeReason::PushReceived),
                request_state("req_media", "public"),
                timeline(&format!("req_{index}"), "public", index),
                attachment("req_media", &fixture.published_attachment, "public"),
                attachment("req_media", &format!("attachment_{index}"), "public"),
            ] {
                state.repo_events.publish_event(event);
            }
        }
        let statements = Arc::new(AtomicUsize::new(0));
        let counting =
            tracing_subscriber::registry().with(StatementCounter(Arc::clone(&statements)));
        let (replayed, _) = reconnect(state, None, fixture.since)
            .with_subscriber(counting)
            .await;
        assert!(replayed.len() as u64 >= missed * 3);
        costs.push(statements.load(Ordering::Relaxed));
    }
    assert!(costs[0] > 0);
    assert_eq!(costs[0], costs[1]);
}
