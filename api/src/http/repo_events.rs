use crate::{
    auth::scope::optional_scope_user,
    error::ApiError,
    http::extract::find_read_access,
    repo_events::{
        DeliveredRepoEvent, RepoChangeEvent, RepoChangeKind, RepoChangeReason,
        affects_repository_access, repository_change_event, synced_event, unix_now_ms,
    },
    state::AppState,
};
use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    response::sse::{Event, KeepAlive, Sse},
};
use futures_util::stream;
use scope_domain::{
    account::UserAccount,
    repository::access::RepositoryAccessContext,
    repository::{RepositoryIncarnation, repo_id},
    requests::{Request, RequestPolicyDecision, RequestViewer, request_policy},
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    convert::Infallible,
    time::Duration,
};
use tokio::sync::{
    OnceCell,
    broadcast::{
        self,
        error::{RecvError, TryRecvError},
    },
};
use tokio_stream::{Stream, StreamExt, iter};

const CLIENT_RESYNC_VERSION: u64 = 9_007_199_254_740_991;
const RECONCILIATION_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Deserialize)]
pub(crate) struct RepoEventsQuery {
    since: Option<u64>,
}

pub(crate) async fn repo_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo_name)): Path<(String, String)>,
    Query(query): Query<RepoEventsQuery>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let user = optional_scope_user(&state, &headers).await?;
    let repo_id = repo_id(&owner, &repo_name);
    let receiver = state.repo_events.subscribe(&repo_id);
    let opened = async {
        let (access_generation, repo) = current_access(
            &state,
            &repo_id,
            &owner,
            &repo_name,
            user.as_ref().map(|user| user.id.as_str()),
        )
        .await?;
        let mut stream_state = RepoEventStreamState {
            access_generation,
            finished: false,
            headers,
            owner,
            receiver,
            reconciliation: reconciliation_interval(),
            repo,
            repo_id: repo_id.clone(),
            repo_name,
            state: state.clone(),
            user,
        };
        let initial = stream_state.catch_up(query.since).await?;
        Ok::<_, ApiError>((stream_state, initial))
    };
    let (stream_state, initial) = match opened.await {
        Ok(opened) => opened,
        Err(error) => {
            state.repo_events.remove_if_idle(&repo_id);
            return Err(error);
        }
    };
    let updates = stream::unfold(stream_state, |mut stream_state| async move {
        if stream_state.finished {
            return None;
        }
        loop {
            let event = tokio::select! {
                biased;
                _ = stream_state.reconciliation.tick() => {
                    if let Err(error) = stream_state.reconcile().await {
                        stream_state.finished = true;
                        return Some((Ok(sse_error_event(error)), stream_state));
                    }
                    let incarnation = stream_state.repo.incarnation();
                    match stream_state.receiver.try_recv() {
                        Ok(event) => event,
                        Err(TryRecvError::Empty) => synced_event(&incarnation, unix_now_ms()).into(),
                        Err(TryRecvError::Lagged(_)) => lagged_event(&incarnation).into(),
                        Err(TryRecvError::Closed) => return None,
                    }
                }
                event = stream_state.receiver.recv() => match event {
                    Ok(event) => event,
                    Err(RecvError::Lagged(_)) => lagged_event(&stream_state.repo.incarnation()).into(),
                    Err(RecvError::Closed) => return None,
                },
            };

            match stream_state.deliver(event).await {
                Ok(Some(event)) => return Some((Ok(sse_event(event)), stream_state)),
                Ok(None) => continue,
                Err(error) => {
                    stream_state.finished = true;
                    return Some((Ok(sse_error_event(error)), stream_state));
                }
            }
        }
    });

    Ok(
        Sse::new(iter(initial.into_iter().map(|event| Ok(sse_event(event)))).chain(updates))
            .keep_alive(
                KeepAlive::new()
                    .interval(Duration::from_secs(20))
                    .text("keep-alive"),
            ),
    )
}

struct RepoEventStreamState {
    access_generation: u64,
    finished: bool,
    headers: HeaderMap,
    owner: String,
    receiver: broadcast::Receiver<DeliveredRepoEvent>,
    reconciliation: tokio::time::Interval,
    repo: RepositoryAccessContext,
    repo_id: String,
    repo_name: String,
    state: AppState,
    user: Option<UserAccount>,
}

impl RepoEventStreamState {
    fn user_id(&self) -> Option<&str> {
        self.user.as_ref().map(|user| user.id.as_str())
    }

    async fn catch_up(&mut self, since: Option<u64>) -> Result<Vec<RepoChangeEvent>, ApiError> {
        let incarnation = self.repo.incarnation();
        let caught_up_ms = unix_now_ms();
        let mut initial = Vec::new();
        if let Some(since) = since {
            let missed = self
                .state
                .repo_events
                .changes_since(&self.repo_id, since)
                .filter(|missed| {
                    missed
                        .iter()
                        .all(|event| event.incarnation_id == incarnation.incarnation_id())
                });
            let replayed = match missed {
                Some(missed) => self.replay_if_unchanged(missed).await?,
                None => None,
            };
            match replayed {
                Some(replayed) => initial.extend(replayed),
                None => initial.extend(event_for_access(&self.repo, lagged_event(&incarnation))),
            }
        }
        self.refresh_access_if_changed().await?;
        initial.extend(event_for_access(
            &self.repo,
            synced_event(&incarnation, caught_up_ms),
        ));
        Ok(initial)
    }

    async fn replay_if_unchanged(
        &mut self,
        missed: Vec<RepoChangeEvent>,
    ) -> Result<Option<Vec<RepoChangeEvent>>, ApiError> {
        self.refresh_access_if_changed().await?;
        let read_at = (
            self.access_generation,
            self.state.repo_events.request_generation(&self.repo_id),
        );
        let reads = self.replay_reads(&missed).await?;
        let mut replayed = Vec::new();
        for event in missed {
            replayed.extend(
                event_for_viewer(
                    &self.state,
                    &self.repo,
                    self.user_id(),
                    event,
                    RequestReads::Replay(&reads),
                )
                .await?,
            );
        }
        let events = &self.state.repo_events;
        let still_current = events.access_generation(&self.repo_id) == read_at.0
            && events.request_generation(&self.repo_id) == read_at.1;
        Ok(still_current.then_some(replayed))
    }

    async fn replay_reads(&self, missed: &[RepoChangeEvent]) -> Result<ReplayReads, ApiError> {
        let mut request_ids = BTreeSet::new();
        let mut attachment_ids = BTreeSet::new();
        for event in missed {
            match event_for_access(&self.repo, event.clone()).map(|event| event.kind) {
                Some(
                    RepoChangeKind::RequestStateChanged { request_id, .. }
                    | RepoChangeKind::RequestTimelineChanged { request_id, .. },
                ) => {
                    request_ids.insert(request_id);
                }
                Some(RepoChangeKind::RequestAttachmentChanged { attachment_id, .. }) => {
                    attachment_ids.insert(attachment_id);
                }
                Some(
                    RepoChangeKind::Synced { .. }
                    | RepoChangeKind::Lagged
                    | RepoChangeKind::HomeInvalidated { .. }
                    | RepoChangeKind::ThemeInvalidated { .. }
                    | RepoChangeKind::DependenciesChanged
                    | RepoChangeKind::GitHubWorkflowRunsChanged
                    | RepoChangeKind::GitHubWorkflowRunChanged { .. }
                    | RepoChangeKind::GitHubWorkflowRunsExpired
                    | RepoChangeKind::RepositoryChanged { .. },
                )
                | None => {}
            }
        }
        let metadata = &self.state.metadata;
        let requests = metadata
            .requests()
            .request_policies(&self.repo, &request_ids, self.user_id())
            .await?;
        let attachments = metadata
            .media()
            .repository_attachments_for_viewer(
                &self.repo_id,
                attachment_ids.into_iter().collect(),
                self.user_id(),
            )
            .await?
            .into_iter()
            .map(|attachment| (attachment.request_id, attachment.id))
            .collect();
        Ok(ReplayReads {
            requests,
            attachments,
        })
    }

    async fn reconcile(&mut self) -> Result<(), ApiError> {
        self.revalidate_authentication().await?;
        self.refresh_access().await
    }

    async fn revalidate_authentication(&mut self) -> Result<(), ApiError> {
        let current_user = optional_scope_user(&self.state, &self.headers).await?;
        if current_user.as_ref().map(|user| &user.id) != self.user.as_ref().map(|user| &user.id) {
            return Err(ApiError::unauthorized(
                "event stream identity changed; reconnect",
            ));
        }
        self.user = current_user;
        Ok(())
    }

    async fn refresh_access(&mut self) -> Result<(), ApiError> {
        let (access_generation, repo) = current_access(
            &self.state,
            &self.repo_id,
            &self.owner,
            &self.repo_name,
            self.user_id(),
        )
        .await?;
        if repo.incarnation() != self.repo.incarnation() {
            return Err(ApiError::conflict(
                "repository was recreated; reconnect event stream",
            ));
        }
        self.access_generation = access_generation;
        self.repo = repo;
        Ok(())
    }

    async fn refresh_access_if_changed(&mut self) -> Result<(), ApiError> {
        if self.state.repo_events.access_generation(&self.repo_id) == self.access_generation {
            return Ok(());
        }
        self.refresh_access().await
    }

    async fn deliver(
        &mut self,
        delivered: DeliveredRepoEvent,
    ) -> Result<Option<RepoChangeEvent>, ApiError> {
        let incarnation = self.repo.incarnation();
        if delivered.event.repo_id != incarnation.repository_id() {
            return Ok(None);
        }
        let delivered = if delivered.event.incarnation_id == incarnation.incarnation_id() {
            delivered
        } else {
            lagged_event(&incarnation).into()
        };
        if affects_repository_access(&delivered.event.kind) {
            self.refresh_access().await?;
        } else {
            self.refresh_access_if_changed().await?;
        }
        let request = self.state.repo_events.request_lookup(&delivered);
        event_for_viewer(
            &self.state,
            &self.repo,
            self.user_id(),
            delivered.event,
            RequestReads::Cached(&request),
        )
        .await
    }
}

async fn current_access(
    state: &AppState,
    repo_id: &str,
    owner: &str,
    repo_name: &str,
    user_id: Option<&str>,
) -> Result<(u64, RepositoryAccessContext), ApiError> {
    let access_generation = state.repo_events.access_generation(repo_id);
    let repo = find_read_access(state, owner, repo_name, user_id).await?;
    Ok((access_generation, repo))
}

fn lagged_event(incarnation: &RepositoryIncarnation) -> RepoChangeEvent {
    repository_change_event(incarnation, CLIENT_RESYNC_VERSION, RepoChangeReason::Lagged)
}

fn reconciliation_interval() -> tokio::time::Interval {
    let mut interval = tokio::time::interval_at(
        tokio::time::Instant::now() + RECONCILIATION_INTERVAL,
        RECONCILIATION_INTERVAL,
    );
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval
}

async fn event_for_viewer(
    state: &AppState,
    repo: &RepositoryAccessContext,
    user_id: Option<&str>,
    event: RepoChangeEvent,
    reads: RequestReads<'_>,
) -> Result<Option<RepoChangeEvent>, ApiError> {
    if let RepoChangeKind::HomeInvalidated { personal_user_id }
    | RepoChangeKind::ThemeInvalidated { personal_user_id } = &event.kind
    {
        if personal_user_id.is_some() && personal_user_id.as_deref() != user_id {
            return Ok(None);
        }
        let reason = if matches!(event.kind, RepoChangeKind::HomeInvalidated { .. }) {
            "home-updated"
        } else if personal_user_id.is_some() {
            "personal-theme-updated"
        } else {
            "theme-updated"
        };
        return Ok(Some(RepoChangeEvent {
            kind: RepoChangeKind::RepositoryChanged {
                reason: reason.to_owned(),
                request_view: None,
            },
            ..event
        }));
    }
    let Some(event) = event_for_access(repo, event) else {
        return Ok(None);
    };
    let request = RequestLookup {
        state,
        repo,
        user_id,
        reads,
    };
    let visible = match &event.kind {
        RepoChangeKind::HomeInvalidated { .. } | RepoChangeKind::ThemeInvalidated { .. } => false,
        RepoChangeKind::RequestStateChanged { request_id, .. } => {
            request
                .visible(request_id, |policy| policy.exact_visible)
                .await?
        }
        RepoChangeKind::RequestTimelineChanged { request_id, .. } => {
            request
                .visible(request_id, |policy| policy.activity_stream_visible)
                .await?
        }
        RepoChangeKind::RequestAttachmentChanged {
            request_id,
            attachment_id,
            ..
        } => match reads {
            RequestReads::Cached(_) => state
                .metadata
                .media()
                .request_attachment_for_viewer(request_id, attachment_id, user_id)
                .await?
                .is_some(),
            RequestReads::Replay(replay) => replay
                .attachments
                .contains(&(request_id.clone(), attachment_id.clone())),
        },
        RepoChangeKind::Synced { .. }
        | RepoChangeKind::Lagged
        | RepoChangeKind::DependenciesChanged
        | RepoChangeKind::GitHubWorkflowRunsChanged
        | RepoChangeKind::GitHubWorkflowRunChanged { .. }
        | RepoChangeKind::GitHubWorkflowRunsExpired
        | RepoChangeKind::RepositoryChanged { .. } => true,
    };
    Ok(visible.then_some(event))
}

struct ReplayReads {
    requests: BTreeMap<String, RequestPolicyDecision>,
    attachments: BTreeSet<(String, String)>,
}

#[derive(Clone, Copy)]
enum RequestReads<'a> {
    Cached(&'a OnceCell<Option<Request>>),
    Replay(&'a ReplayReads),
}

struct RequestLookup<'a> {
    state: &'a AppState,
    repo: &'a RepositoryAccessContext,
    user_id: Option<&'a str>,
    reads: RequestReads<'a>,
}

impl RequestLookup<'_> {
    async fn visible(
        &self,
        request_id: &str,
        flag: fn(RequestPolicyDecision) -> bool,
    ) -> Result<bool, ApiError> {
        let cached = match self.reads {
            RequestReads::Cached(cached) => cached,
            RequestReads::Replay(replay) => {
                return Ok(replay.requests.get(request_id).copied().is_some_and(flag));
            }
        };
        let requests = self.state.metadata.requests();
        let Some(request) = cached
            .get_or_try_init(|| async { requests.request_by_id(request_id).await })
            .await?
        else {
            return Ok(false);
        };
        let visible_as = |is_invitee| {
            flag(request_policy(
                request,
                RequestViewer::new(self.repo.access.clone(), self.user_id, is_invitee),
                &self.repo.views,
            ))
        };
        match self.user_id {
            Some(user_id) if visible_as(false) != visible_as(true) => Ok(visible_as(
                requests.request_is_invitee(request_id, user_id).await?,
            )),
            _ => Ok(visible_as(false)),
        }
    }
}

fn event_for_access(
    repo: &RepositoryAccessContext,
    event: RepoChangeEvent,
) -> Option<RepoChangeEvent> {
    if repo.reads_full_view() {
        return Some(event);
    }

    let reads = |view: &scope_api_contract::ViewId| repo.can_read_view(&view.clone().into());
    let visible = match &event.kind {
        RepoChangeKind::DependenciesChanged
        | RepoChangeKind::GitHubWorkflowRunsChanged
        | RepoChangeKind::GitHubWorkflowRunChanged { .. }
        | RepoChangeKind::GitHubWorkflowRunsExpired => false,
        RepoChangeKind::RequestStateChanged { view, .. }
        | RepoChangeKind::RequestTimelineChanged { view, .. }
        | RepoChangeKind::RequestAttachmentChanged { view, .. } => {
            return reads(view).then_some(RepoChangeEvent {
                version: 0,
                ..event
            });
        }
        RepoChangeKind::RepositoryChanged {
            reason,
            request_view,
        } => {
            let members_only = RepoChangeReason::parse(reason)
                .is_some_and(RepoChangeReason::concerns_only_members);
            request_view.as_ref().is_none_or(reads)
                && (repo.access.is_maintainer() || !members_only)
        }
        RepoChangeKind::Synced { .. }
        | RepoChangeKind::Lagged
        | RepoChangeKind::HomeInvalidated { .. }
        | RepoChangeKind::ThemeInvalidated { .. } => true,
    };
    visible.then(|| redacted_event(event))
}

fn redacted_event(event: RepoChangeEvent) -> RepoChangeEvent {
    RepoChangeEvent {
        kind: match event.kind {
            kind @ (RepoChangeKind::Synced { .. } | RepoChangeKind::Lagged) => kind,
            RepoChangeKind::HomeInvalidated { .. }
            | RepoChangeKind::ThemeInvalidated { .. }
            | RepoChangeKind::DependenciesChanged
            | RepoChangeKind::GitHubWorkflowRunsChanged
            | RepoChangeKind::GitHubWorkflowRunChanged { .. }
            | RepoChangeKind::GitHubWorkflowRunsExpired
            | RepoChangeKind::RepositoryChanged { .. }
            | RepoChangeKind::RequestStateChanged { .. }
            | RepoChangeKind::RequestTimelineChanged { .. }
            | RepoChangeKind::RequestAttachmentChanged { .. } => {
                RepoChangeKind::RepositoryChanged {
                    reason: RepoChangeReason::Redacted.as_str().to_string(),
                    request_view: None,
                }
            }
        },
        repo_id: event.repo_id,
        incarnation_id: event.incarnation_id,
        version: 0,
    }
}

fn sse_event(mut event: RepoChangeEvent) -> Event {
    if let RepoChangeKind::RepositoryChanged { request_view, .. } = &mut event.kind {
        *request_view = None;
    }
    #[expect(clippy::expect_used)]
    let data = serde_json::to_string(&event)
        .expect("repo change events are plain structs that serialize as JSON");
    Event::default().event("repo-change").data(data)
}

fn sse_error_event(error: ApiError) -> Event {
    let (_, body) = error.into_public_parts();
    #[expect(clippy::expect_used)]
    let data = serde_json::to_string(&body)
        .expect("public API error bodies are plain structs that serialize as JSON");
    Event::default().event("error").data(data)
}
