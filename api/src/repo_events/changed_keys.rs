use super::{REPLAY_CLOCK_SKEW_MS, RepoChangeEvent, RepoChangeKind};
use std::collections::BTreeMap;

pub(super) const CHANGED_KEYS_PER_REPO: usize = 50;
pub(super) const CHANGED_KEY_REPOS: usize = 1_024;

#[derive(Debug)]
pub(super) struct ChangedKeyLog {
    complete_after_ms: u64,
    evicted_repo_through_ms: u64,
    sequence: u64,
    repos: BTreeMap<String, RepoChangedKeys>,
}

#[derive(Debug, Default)]
struct RepoChangedKeys {
    complete_after_ms: u64,
    latest_at_ms: u64,
    keys: BTreeMap<String, LatestChange>,
}

#[derive(Debug)]
struct LatestChange {
    received_at_ms: u64,
    sequence: u64,
    event: RepoChangeEvent,
}

impl ChangedKeyLog {
    pub(super) fn new(now_ms: u64) -> Self {
        Self {
            complete_after_ms: now_ms,
            evicted_repo_through_ms: now_ms,
            sequence: 0,
            repos: BTreeMap::new(),
        }
    }

    pub(super) fn record(&mut self, event: &RepoChangeEvent, now_ms: u64) {
        let Some(key) = coalescing_key(&event.kind) else {
            return;
        };
        if !self.repos.contains_key(&event.repo_id) && self.repos.len() >= CHANGED_KEY_REPOS {
            self.evict_stalest_repo();
        }
        self.sequence += 1;
        let repo = self.repos.entry(event.repo_id.clone()).or_default();
        repo.latest_at_ms = repo.latest_at_ms.max(now_ms);
        repo.keys.insert(
            key,
            LatestChange {
                received_at_ms: now_ms,
                sequence: self.sequence,
                event: event.clone(),
            },
        );
        if repo.keys.len() > CHANGED_KEYS_PER_REPO {
            repo.evict_oldest_key();
        }
    }

    pub(super) fn since(&self, repo_id: &str, since_ms: u64) -> Option<Vec<RepoChangeEvent>> {
        let from_ms = since_ms.saturating_sub(REPLAY_CLOCK_SKEW_MS);
        let repo = self.repos.get(repo_id);
        let complete_after_ms = match repo {
            Some(repo) => self.complete_after_ms.max(repo.complete_after_ms),
            None => self.complete_after_ms.max(self.evicted_repo_through_ms),
        };
        if from_ms < complete_after_ms {
            return None;
        }
        let mut replay = repo.map_or_else(Vec::new, |repo| {
            repo.keys
                .values()
                .filter(|change| change.received_at_ms >= from_ms)
                .collect::<Vec<_>>()
        });
        replay.sort_by_key(|change| change.sequence);
        Some(
            replay
                .into_iter()
                .map(|change| change.event.clone())
                .collect(),
        )
    }

    pub(super) fn forget(&mut self, now_ms: u64) {
        let horizon = now_ms.saturating_add(1);
        self.complete_after_ms = self.complete_after_ms.max(horizon);
        self.evicted_repo_through_ms = self.evicted_repo_through_ms.max(horizon);
        self.repos.clear();
    }

    fn evict_stalest_repo(&mut self) {
        let Some(stalest) = self
            .repos
            .iter()
            .min_by_key(|(_, repo)| repo.latest_at_ms)
            .map(|(repo_id, _)| repo_id.clone())
        else {
            return;
        };
        if let Some(evicted) = self.repos.remove(&stalest) {
            self.evicted_repo_through_ms = self
                .evicted_repo_through_ms
                .max(evicted.latest_at_ms.saturating_add(1));
        }
    }
}

impl RepoChangedKeys {
    fn evict_oldest_key(&mut self) {
        let Some(oldest) = self
            .keys
            .iter()
            .min_by_key(|(_, change)| change.sequence)
            .map(|(key, _)| key.clone())
        else {
            return;
        };
        if let Some(evicted) = self.keys.remove(&oldest) {
            self.complete_after_ms = self
                .complete_after_ms
                .max(evicted.received_at_ms.saturating_add(1));
        }
    }
}

fn coalescing_key(kind: &RepoChangeKind) -> Option<String> {
    Some(match kind {
        RepoChangeKind::Synced { .. } => return None,
        RepoChangeKind::Lagged => "lagged".to_string(),
        RepoChangeKind::HomeInvalidated { personal_user_id } => personal_user_id
            .as_ref()
            .map_or_else(|| "home".to_string(), |id| format!("home\0{id}")),
        RepoChangeKind::ThemeInvalidated { personal_user_id } => personal_user_id
            .as_ref()
            .map_or_else(|| "theme".to_string(), |id| format!("theme\0{id}")),
        RepoChangeKind::DependenciesChanged => "dependencies".to_string(),
        RepoChangeKind::GitHubWorkflowRunsChanged => "workflow-runs".to_string(),
        RepoChangeKind::GitHubWorkflowRunsExpired => "workflow-runs-expired".to_string(),
        RepoChangeKind::GitHubWorkflowRunChanged { github_run_id } => {
            format!("workflow-run\0{github_run_id}")
        }
        RepoChangeKind::RepositoryChanged {
            reason,
            request_view,
        } => {
            let view = request_view.as_ref().map_or("", |view| view.as_str());
            format!("repository\0{reason}\0{view}")
        }
        RepoChangeKind::RequestStateChanged { request_id, view } => {
            format!("request-state\0{request_id}\0{}", view.as_str())
        }
        RepoChangeKind::RequestTimelineChanged {
            request_id,
            discussion_id,
            view,
            ..
        } => format!(
            "request-timeline\0{request_id}\0{discussion_id}\0{}",
            view.as_str()
        ),
        RepoChangeKind::RequestAttachmentChanged {
            request_id,
            attachment_id,
            view,
        } => format!(
            "request-attachment\0{request_id}\0{attachment_id}\0{}",
            view.as_str()
        ),
    })
}
