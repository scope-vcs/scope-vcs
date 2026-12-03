use crate::{
    repo_events::{
        REQUEST_SUMMARY_REFRESH_VERSION, RepoChangeEvent, RepoChangeKind, RepoChangeReason,
        repository_change_event, request_timeline_change_event,
    },
    runtime_role::RuntimeRole,
    state::AppState,
};
use scope_domain::{repository::RepositoryIncarnation, requests::Request, views::ViewId};
use scope_product_analytics::ProductEvent;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wakeup {
    AutoMerge,
    ClerkUserDeletion,
    GitHubJobLogs,
    GitHubJobReads,
    GitHubPullRequests,
    GitHubPushes,
    GitHubReviewBotStatuses,
    GitHubIssueImports,
    GitHubReviewImports,
    GitHubRunImports,
    GitHubWebhookDeliveries,
    InviteEmails,
    RequestDiffStats,
}

impl Wakeup {
    pub(crate) const ALL: [Self; 13] = [
        Self::AutoMerge,
        Self::ClerkUserDeletion,
        Self::GitHubJobLogs,
        Self::GitHubJobReads,
        Self::GitHubPullRequests,
        Self::GitHubPushes,
        Self::GitHubReviewBotStatuses,
        Self::GitHubIssueImports,
        Self::GitHubReviewImports,
        Self::GitHubRunImports,
        Self::GitHubWebhookDeliveries,
        Self::InviteEmails,
        Self::RequestDiffStats,
    ];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::AutoMerge => "auto_merge",
            Self::ClerkUserDeletion => "clerk_user_deletion",
            Self::GitHubJobLogs => "github_job_logs",
            Self::GitHubJobReads => "github_job_reads",
            Self::GitHubPullRequests => "github_pull_requests",
            Self::GitHubPushes => "github_pushes",
            Self::GitHubReviewBotStatuses => "github_review_bot_statuses",
            Self::GitHubIssueImports => "github_issue_imports",
            Self::GitHubReviewImports => "github_review_imports",
            Self::GitHubRunImports => "github_run_imports",
            Self::GitHubWebhookDeliveries => "github_webhook_deliveries",
            Self::InviteEmails => "invite_emails",
            Self::RequestDiffStats => "request_diff_stats",
        }
    }

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|wakeup| wakeup.as_str() == name)
    }
}

pub(crate) enum AfterCommit {
    Live {
        event: RepoChangeEvent,
        description: &'static str,
    },
    Analytics(ProductEvent),
    Wake(Wakeup),
}

impl AfterCommit {
    pub(crate) fn repo_change(
        incarnation: &RepositoryIncarnation,
        version: u64,
        reason: RepoChangeReason,
    ) -> Self {
        Self::Live {
            event: repository_change_event(incarnation, version, reason),
            description: "repo change",
        }
    }

    pub(crate) fn request_summary(
        incarnation: &RepositoryIncarnation,
        reason: RepoChangeReason,
    ) -> Self {
        Self::repo_change(incarnation, REQUEST_SUMMARY_REFRESH_VERSION, reason)
    }

    pub(crate) fn request_state(incarnation: &RepositoryIncarnation, request: &Request) -> Self {
        Self::Live {
            event: RepoChangeEvent {
                repo_id: incarnation.repository_id().to_string(),
                incarnation_id: incarnation.incarnation_id().to_string(),
                version: REQUEST_SUMMARY_REFRESH_VERSION,
                kind: RepoChangeKind::RequestStateChanged {
                    request_id: request.id.clone(),
                    view: request.view.clone().into(),
                },
            },
            description: "request state",
        }
    }

    pub(crate) fn request_timeline(
        incarnation: &RepositoryIncarnation,
        request_id: String,
        discussion_id: String,
        through_position: u64,
        view: ViewId,
    ) -> Self {
        Self::Live {
            event: request_timeline_change_event(
                incarnation,
                request_id,
                discussion_id,
                through_position,
                view,
            ),
            description: "request discussion",
        }
    }

    pub(crate) fn dependencies_changed(incarnation: &RepositoryIncarnation, version: u64) -> Self {
        Self::Live {
            event: RepoChangeEvent {
                repo_id: incarnation.repository_id().to_string(),
                incarnation_id: incarnation.incarnation_id().to_string(),
                version,
                kind: RepoChangeKind::DependenciesChanged,
            },
            description: "dependency report change",
        }
    }

    pub(crate) fn github_workflow_runs(incarnation: &RepositoryIncarnation) -> Self {
        Self::Live {
            event: RepoChangeEvent {
                repo_id: incarnation.repository_id().to_string(),
                incarnation_id: incarnation.incarnation_id().to_string(),
                version: 0,
                kind: RepoChangeKind::GitHubWorkflowRunsChanged,
            },
            description: "GitHub workflow run",
        }
    }

    pub(crate) fn github_workflow_run(
        incarnation: &RepositoryIncarnation,
        github_run_id: u64,
    ) -> Self {
        Self::Live {
            event: RepoChangeEvent {
                repo_id: incarnation.repository_id().to_string(),
                incarnation_id: incarnation.incarnation_id().to_string(),
                version: 0,
                kind: RepoChangeKind::GitHubWorkflowRunChanged { github_run_id },
            },
            description: "GitHub workflow job",
        }
    }

    pub(crate) fn github_workflow_runs_expired(incarnation: &RepositoryIncarnation) -> Self {
        Self::Live {
            event: RepoChangeEvent {
                repo_id: incarnation.repository_id().to_string(),
                incarnation_id: incarnation.incarnation_id().to_string(),
                version: 0,
                kind: RepoChangeKind::GitHubWorkflowRunsExpired,
            },
            description: "GitHub workflow run retention",
        }
    }
}

impl AppState {
    pub(crate) fn after_commit(&self, effects: impl IntoIterator<Item = AfterCommit>) {
        for effect in effects {
            match effect {
                AfterCommit::Live { event, description } => self.publish_live(event, description),
                AfterCommit::Analytics(event) => self.product_analytics.capture(event),
                AfterCommit::Wake(wakeup) => self.wake(wakeup),
            }
        }
    }

    pub(crate) async fn after_commit_request_state(
        &self,
        incarnation: &RepositoryIncarnation,
        request_id: &str,
    ) {
        let request = match self.metadata.requests().request_by_id(request_id).await {
            Ok(Some(request)) if request.repo_id == incarnation.repository_id() => request,
            Ok(_) => return,
            Err(error) => {
                tracing::warn!(request_id, error = %error, "reading request for state notification failed");
                return;
            }
        };
        self.after_commit([AfterCommit::request_state(incarnation, &request)]);
    }

    fn wake(&self, wakeup: Wakeup) {
        self.wakeups.get(wakeup).notify_one();
        if self.runtime_role == RuntimeRole::Api
            && let Err(error) = self.metadata.jobs().queue_worker_wakeup(wakeup.as_str())
        {
            tracing::warn!(
                wakeup = wakeup.as_str(),
                error = %error.message,
                "failed to publish worker wakeup"
            );
        }
    }

    fn publish_live(&self, event: RepoChangeEvent, description: &'static str) {
        self.repo_events.publish_event(event.clone());
        let payload = match self.repo_events.notification_payload(&event) {
            Ok(payload) => payload,
            Err(error) => {
                tracing::warn!(repo_id = %event.repo_id, %error, "failed to serialize {description} notification");
                return;
            }
        };
        if let Err(error) = self
            .metadata
            .repositories()
            .queue_repo_change_notification(payload)
        {
            tracing::warn!(
                repo_id = %event.repo_id,
                error = %error.message,
                "failed to publish {description} notification"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Wakeup;

    #[test]
    fn wakeup_names_round_trip_in_discriminant_order() {
        for (index, wakeup) in Wakeup::ALL.into_iter().enumerate() {
            assert_eq!(wakeup as usize, index);
            assert_eq!(Wakeup::from_name(wakeup.as_str()), Some(wakeup));
        }
        assert_eq!(Wakeup::from_name("notifications-lost"), None);
    }
}
