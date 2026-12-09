use scope_api_contract::RepoChangeNotification;
pub(crate) use scope_api_contract::{RepoChangeEvent, RepoChangeKind};
use scope_domain::repository::RepositoryIncarnation;
use scope_domain::requests::Request;
use scope_domain::views::ViewId;
use std::{
    collections::{BTreeMap, VecDeque, btree_map::Entry},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::{OnceCell, broadcast};

mod changed_keys;
use changed_keys::ChangedKeyLog;

const REPO_CHANGE_CHANNEL_CAPACITY: usize = 128;
const RECENT_CHANGE_RETENTION_MS: u64 = 120_000;
const RECENT_CHANGES_PER_REPO: usize = 256;
const REPLAY_CLOCK_SKEW_MS: u64 = 5_000;
pub(crate) const REQUEST_SUMMARY_REFRESH_VERSION: u64 = 0;

macro_rules! repo_change_reasons {
    ($($reason:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum RepoChangeReason {
            $($reason),+
        }

        impl RepoChangeReason {
            pub(crate) const ALL: &'static [Self] = &[$(Self::$reason),+];

            pub(crate) fn as_str(self) -> &'static str {
                match self {
                    $(Self::$reason => $name),+
                }
            }
        }
    };
}

repo_change_reasons! {
    Redacted => "repo-changed",
    Lagged => "lagged",
    RepoDeleted => "repo-deleted",
    ConfigApplied => "config-applied",
    MetadataUpdated => "metadata-updated",
    RequestMerged => "request-merged",
    RequestDeleted => "request-deleted",
    RequestClosed => "request-closed",
    RequestReopened => "request-reopened",
    RequestStarted => "request-started",
    RequestIdentityEdited => "request-identity-edited",
    RequestWorkChanged => "request-work-changed",
    RequestLinksChanged => "request-links-changed",
    RequestInviteeLeft => "request-invitee-left",
    RequestRevised => "request-revised",
    RequestChecksUpdated => "request-checks-updated",
    RequestStackUpdated => "request-stack-updated",
    MemberAdded => "member-added",
    InviteUpdated => "invite-updated",
    MemberPermissionsChanged => "member-permissions-changed",
    InviteRevoked => "invite-revoked",
    MemberRemoved => "member-removed",
    ContributorDeleted => "contributor-deleted",
    FirstPushApplied => "first-push-applied",
    PushReceived => "push-received",
    RequestSubmitted => "request-submitted",
    RequestRated => "request-rated",
    RequestInviteeAdded => "request-invitee-added",
    RequestInviteeRemoved => "request-invitee-removed",
    RequestAttentionChanged => "request-attention-changed",
    GitHubConnectionChanged => "github-connection-changed",
}

impl RepoChangeReason {
    pub(crate) fn parse(reason: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|known| known.as_str() == reason)
    }

    pub(crate) fn affects_repository_access(self) -> bool {
        match self {
            Self::Redacted
            | Self::Lagged
            | Self::RepoDeleted
            | Self::ConfigApplied
            | Self::MemberAdded
            | Self::InviteUpdated
            | Self::MemberPermissionsChanged
            | Self::InviteRevoked
            | Self::MemberRemoved
            | Self::ContributorDeleted
            | Self::FirstPushApplied
            | Self::PushReceived
            | Self::RequestMerged => true,
            Self::MetadataUpdated
            | Self::RequestDeleted
            | Self::RequestClosed
            | Self::RequestReopened
            | Self::RequestStarted
            | Self::RequestIdentityEdited
            | Self::RequestWorkChanged
            | Self::RequestLinksChanged
            | Self::RequestInviteeLeft
            | Self::RequestRevised
            | Self::RequestChecksUpdated
            | Self::RequestStackUpdated
            | Self::RequestSubmitted
            | Self::RequestRated
            | Self::RequestInviteeAdded
            | Self::RequestInviteeRemoved
            | Self::RequestAttentionChanged
            | Self::GitHubConnectionChanged => false,
        }
    }
}

pub(crate) fn affects_repository_access(kind: &RepoChangeKind) -> bool {
    match kind {
        RepoChangeKind::Lagged => true,
        RepoChangeKind::RepositoryChanged { reason } => {
            RepoChangeReason::parse(reason).is_none_or(RepoChangeReason::affects_repository_access)
        }
        RepoChangeKind::Synced { .. }
        | RepoChangeKind::DependenciesChanged
        | RepoChangeKind::GitHubWorkflowRunsChanged
        | RepoChangeKind::GitHubWorkflowRunsExpired
        | RepoChangeKind::GitHubWorkflowRunChanged { .. }
        | RepoChangeKind::RequestStateChanged { .. }
        | RepoChangeKind::RequestTimelineChanged { .. }
        | RepoChangeKind::RequestAttachmentChanged { .. } => false,
    }
}

fn affects_request_visibility(kind: &RepoChangeKind) -> bool {
    match kind {
        RepoChangeKind::Lagged | RepoChangeKind::RequestStateChanged { .. } => true,
        RepoChangeKind::RepositoryChanged { reason } => {
            RepoChangeReason::parse(reason).is_none_or(|reason| {
                matches!(
                    reason,
                    RepoChangeReason::Redacted
                        | RepoChangeReason::Lagged
                        | RepoChangeReason::RequestDeleted
                        | RepoChangeReason::RequestClosed
                        | RepoChangeReason::RequestReopened
                        | RepoChangeReason::RequestSubmitted
                        | RepoChangeReason::RequestMerged
                )
            })
        }
        RepoChangeKind::Synced { .. }
        | RepoChangeKind::DependenciesChanged
        | RepoChangeKind::GitHubWorkflowRunsChanged
        | RepoChangeKind::GitHubWorkflowRunsExpired
        | RepoChangeKind::GitHubWorkflowRunChanged { .. }
        | RepoChangeKind::RequestTimelineChanged { .. }
        | RepoChangeKind::RequestAttachmentChanged { .. } => false,
    }
}

#[derive(Clone, Debug)]
pub(crate) struct DeliveredRepoEvent {
    pub(crate) event: RepoChangeEvent,
    request: Arc<OnceCell<Option<Request>>>,
    request_generation: u64,
}

impl From<RepoChangeEvent> for DeliveredRepoEvent {
    fn from(event: RepoChangeEvent) -> Self {
        Self {
            event,
            request: Arc::default(),
            request_generation: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct RepoChangeBus {
    channels: Arc<Mutex<Option<RepoChannels>>>,
    recent: Arc<Mutex<RecentRepoChanges>>,
    origin_id: Arc<str>,
}

#[derive(Debug, Default)]
struct RepoChannels {
    issued_generation: u64,
    repos: BTreeMap<String, RepoChannel>,
}

#[derive(Debug)]
struct RepoChannel {
    sender: broadcast::Sender<DeliveredRepoEvent>,
    access_generation: u64,
    request_generation: u64,
}

impl RepoChannels {
    fn subscribe(&mut self, repo_id: &str) -> broadcast::Receiver<DeliveredRepoEvent> {
        match self.repos.entry(repo_id.to_string()) {
            Entry::Occupied(channel) => channel.get().sender.subscribe(),
            Entry::Vacant(vacant) => {
                self.issued_generation += 1;
                vacant
                    .insert(RepoChannel {
                        sender: broadcast::channel(REPO_CHANGE_CHANNEL_CAPACITY).0,
                        access_generation: self.issued_generation,
                        request_generation: self.issued_generation,
                    })
                    .sender
                    .subscribe()
            }
        }
    }

    fn publish(&mut self, event: &RepoChangeEvent) {
        let Some(channel) = self.repos.get_mut(&event.repo_id) else {
            return;
        };
        if affects_repository_access(&event.kind) {
            self.issued_generation += 1;
            channel.access_generation = self.issued_generation;
        }
        if affects_request_visibility(&event.kind) {
            self.issued_generation += 1;
            channel.request_generation = self.issued_generation;
        }
        let delivered = DeliveredRepoEvent {
            event: event.clone(),
            request: Arc::default(),
            request_generation: channel.request_generation,
        };
        if channel.sender.receiver_count() == 0 || channel.sender.send(delivered).is_err() {
            self.repos.remove(&event.repo_id);
        }
    }

    fn generation(&self, repo_id: &str, of: fn(&RepoChannel) -> u64) -> u64 {
        self.repos.get(repo_id).map_or(u64::MAX, of)
    }
}

impl Default for RepoChangeBus {
    fn default() -> Self {
        Self::complete_after(unix_now_ms())
    }
}

#[derive(Debug)]
struct RecentRepoChanges {
    complete_after_ms: u64,
    repos: BTreeMap<String, RecentChanges>,
    changed_keys: ChangedKeyLog,
}

#[derive(Debug, Default)]
struct RecentChanges {
    complete_after_ms: u64,
    events: VecDeque<(u64, RepoChangeEvent)>,
}

impl RecentRepoChanges {
    fn new(now_ms: u64) -> Self {
        Self {
            complete_after_ms: now_ms,
            repos: BTreeMap::new(),
            changed_keys: ChangedKeyLog::new(now_ms),
        }
    }

    fn record(&mut self, event: &RepoChangeEvent, now_ms: u64) {
        self.changed_keys.record(event, now_ms);
        let repo = self.repos.entry(event.repo_id.clone()).or_default();
        repo.events.push_back((now_ms, event.clone()));
        if repo.events.len() > RECENT_CHANGES_PER_REPO
            && let Some((dropped_at_ms, _)) = repo.events.pop_front()
        {
            repo.complete_after_ms = repo.complete_after_ms.max(dropped_at_ms);
        }
        let horizon_ms = now_ms.saturating_sub(RECENT_CHANGE_RETENTION_MS);
        self.repos.retain(|_, repo| {
            while repo
                .events
                .front()
                .is_some_and(|(received_at_ms, _)| *received_at_ms < horizon_ms)
            {
                repo.events.pop_front();
            }
            !repo.events.is_empty()
        });
    }

    fn since(&self, repo_id: &str, since_ms: u64, now_ms: u64) -> Option<Vec<RepoChangeEvent>> {
        let from_ms = since_ms.saturating_sub(REPLAY_CLOCK_SKEW_MS);
        let repo = self.repos.get(repo_id);
        let complete_after_ms = self
            .complete_after_ms
            .max(now_ms.saturating_sub(RECENT_CHANGE_RETENTION_MS))
            .max(repo.map_or(0, |repo| repo.complete_after_ms));
        if from_ms < complete_after_ms {
            return None;
        }
        Some(repo.map_or_else(Vec::new, |repo| {
            repo.events
                .iter()
                .filter(|(received_at_ms, _)| *received_at_ms >= from_ms)
                .map(|(_, event)| event.clone())
                .collect()
        }))
    }

    fn replay_since(
        &self,
        repo_id: &str,
        since_ms: u64,
        now_ms: u64,
    ) -> Option<Vec<RepoChangeEvent>> {
        self.since(repo_id, since_ms, now_ms)
            .or_else(|| self.changed_keys.since(repo_id, since_ms))
    }

    fn forget(&mut self, now_ms: u64) {
        self.complete_after_ms = now_ms;
        self.repos.clear();
        self.changed_keys.forget(now_ms);
    }
}

impl RepoChangeBus {
    pub(crate) fn complete_after(unix_ms: u64) -> Self {
        Self {
            channels: Arc::new(Mutex::new(Some(RepoChannels::default()))),
            recent: Arc::new(Mutex::new(RecentRepoChanges::new(unix_ms))),
            origin_id: Arc::from(new_origin_id()),
        }
    }

    #[expect(clippy::expect_used)]
    fn channels(&self) -> std::sync::MutexGuard<'_, Option<RepoChannels>> {
        self.channels
            .lock()
            .expect("repo change bus holders do not panic, so the lock is never poisoned")
    }

    #[expect(clippy::expect_used)]
    fn recent(&self) -> std::sync::MutexGuard<'_, RecentRepoChanges> {
        self.recent
            .lock()
            .expect("recent change holders do not panic, so the lock is never poisoned")
    }

    pub(crate) fn origin_id(&self) -> &str {
        &self.origin_id
    }

    pub(crate) fn changes_since(
        &self,
        repo_id: &str,
        since_ms: u64,
    ) -> Option<Vec<RepoChangeEvent>> {
        self.recent().replay_since(repo_id, since_ms, unix_now_ms())
    }

    pub(crate) fn notifications_lost(&self) {
        self.recent().forget(unix_now_ms());
        if let Some(channels) = self.channels().as_mut() {
            channels.repos.clear();
        }
    }

    pub(crate) fn subscribe(&self, repo_id: &str) -> broadcast::Receiver<DeliveredRepoEvent> {
        match self.channels().as_mut() {
            Some(channels) => channels.subscribe(repo_id),
            None => broadcast::channel(1).1,
        }
    }

    pub(crate) fn access_generation(&self, repo_id: &str) -> u64 {
        self.channels().as_ref().map_or(u64::MAX, |channels| {
            channels.generation(repo_id, |channel| channel.access_generation)
        })
    }

    fn request_generation(&self, repo_id: &str) -> u64 {
        self.channels().as_ref().map_or(u64::MAX, |channels| {
            channels.generation(repo_id, |channel| channel.request_generation)
        })
    }

    pub(crate) fn request_lookup(
        &self,
        delivered: &DeliveredRepoEvent,
    ) -> Arc<OnceCell<Option<Request>>> {
        if self.request_generation(&delivered.event.repo_id) == delivered.request_generation {
            delivered.request.clone()
        } else {
            Arc::default()
        }
    }

    pub(crate) fn close(&self) {
        self.channels().take();
    }

    pub(crate) fn remove_if_idle(&self, repo_id: &str) {
        let mut channels = self.channels();
        let Some(channels) = channels.as_mut() else {
            return;
        };
        if channels
            .repos
            .get(repo_id)
            .is_some_and(|channel| channel.sender.receiver_count() == 0)
        {
            channels.repos.remove(repo_id);
        }
    }

    pub(crate) fn publish_event(&self, event: RepoChangeEvent) {
        let mut channels = self.channels();
        self.recent().record(&event, unix_now_ms());
        if let Some(channels) = channels.as_mut() {
            channels.publish(&event);
        }
    }

    pub(crate) fn notification_payload(
        &self,
        event: &RepoChangeEvent,
    ) -> Result<String, serde_json::Error> {
        serde_json::to_string(&RepoChangeNotification {
            event: event.clone(),
            origin_id: self.origin_id().to_string(),
        })
    }

    pub(crate) fn publish_notification_payload(&self, payload: &str) {
        match serde_json::from_str::<RepoChangeNotification>(payload) {
            Ok(notification) if notification.origin_id != self.origin_id() => {
                self.publish_event(notification.event);
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(
                %error,
                payload,
                "ignored malformed repo change notification"
            ),
        }
    }
}

pub(crate) fn repository_change_event(
    incarnation: &RepositoryIncarnation,
    version: u64,
    reason: RepoChangeReason,
) -> RepoChangeEvent {
    RepoChangeEvent {
        repo_id: incarnation.repository_id().to_string(),
        incarnation_id: incarnation.incarnation_id().to_string(),
        version,
        kind: match reason {
            RepoChangeReason::Lagged => RepoChangeKind::Lagged,
            reason @ (RepoChangeReason::Redacted
            | RepoChangeReason::RepoDeleted
            | RepoChangeReason::ConfigApplied
            | RepoChangeReason::MetadataUpdated
            | RepoChangeReason::RequestMerged
            | RepoChangeReason::RequestDeleted
            | RepoChangeReason::RequestClosed
            | RepoChangeReason::RequestReopened
            | RepoChangeReason::RequestStarted
            | RepoChangeReason::RequestIdentityEdited
            | RepoChangeReason::RequestWorkChanged
            | RepoChangeReason::RequestLinksChanged
            | RepoChangeReason::RequestInviteeLeft
            | RepoChangeReason::RequestRevised
            | RepoChangeReason::RequestChecksUpdated
            | RepoChangeReason::RequestStackUpdated
            | RepoChangeReason::MemberAdded
            | RepoChangeReason::InviteUpdated
            | RepoChangeReason::MemberPermissionsChanged
            | RepoChangeReason::InviteRevoked
            | RepoChangeReason::MemberRemoved
            | RepoChangeReason::ContributorDeleted
            | RepoChangeReason::FirstPushApplied
            | RepoChangeReason::PushReceived
            | RepoChangeReason::RequestSubmitted
            | RepoChangeReason::RequestRated
            | RepoChangeReason::RequestInviteeAdded
            | RepoChangeReason::RequestInviteeRemoved
            | RepoChangeReason::RequestAttentionChanged
            | RepoChangeReason::GitHubConnectionChanged) => RepoChangeKind::RepositoryChanged {
                reason: reason.as_str().to_string(),
            },
        },
    }
}

pub(crate) fn synced_event(
    incarnation: &RepositoryIncarnation,
    through_unix_ms: u64,
) -> RepoChangeEvent {
    RepoChangeEvent {
        repo_id: incarnation.repository_id().to_string(),
        incarnation_id: incarnation.incarnation_id().to_string(),
        version: 0,
        kind: RepoChangeKind::Synced { through_unix_ms },
    }
}

pub(crate) fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

pub(crate) fn request_timeline_change_event(
    incarnation: &RepositoryIncarnation,
    request_id: String,
    discussion_id: String,
    through_position: u64,
    view: ViewId,
) -> RepoChangeEvent {
    RepoChangeEvent {
        repo_id: incarnation.repository_id().to_string(),
        incarnation_id: incarnation.incarnation_id().to_string(),
        version: 0,
        kind: RepoChangeKind::RequestTimelineChanged {
            request_id,
            discussion_id,
            through_position,
            view: view.into(),
        },
    }
}

impl crate::state::AppState {
    pub(crate) async fn repository_incarnation(
        &self,
        repo_id: &str,
    ) -> Result<Option<RepositoryIncarnation>, crate::error::ApiError> {
        Ok(self
            .metadata
            .repositories()
            .repository_record(repo_id)
            .await?
            .map(|record| record.incarnation()))
    }
}

fn new_origin_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!("{}-{nanos}", std::process::id())
}

#[cfg(test)]
mod tests;
