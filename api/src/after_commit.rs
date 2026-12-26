use crate::{
    config::RuntimeRole,
    repo_events::{
        REQUEST_SUMMARY_REFRESH_VERSION, RepoChangeEvent, RepoChangeKind, RepoChangeReason,
        repo_event, repository_change_event, request_timeline_change_event,
    },
    state::AppState,
};
use scope_domain::{repository::RepositoryIncarnation, requests::Request, views::ViewId};
use scope_product_analytics::ProductEvent;

macro_rules! wakeups {
    ($($wakeup:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum Wakeup {
            $($wakeup),+
        }

        impl Wakeup {
            pub(crate) const ALL: [Self; [$($name),+].len()] = [$(Self::$wakeup),+];

            pub(crate) fn as_str(self) -> &'static str {
                match self {
                    $(Self::$wakeup => $name),+
                }
            }
        }
    };
}

wakeups! {
    AutoMerge => "auto_merge",
    ClerkUserDeletion => "clerk_user_deletion",
    GitHubJobLogs => "github_job_logs",
    GitHubJobReads => "github_job_reads",
    GitHubPullRequests => "github_pull_requests",
    GitHubPushes => "github_pushes",
    GitHubReviewBotStatuses => "github_review_bot_statuses",
    GitHubIssueImports => "github_issue_imports",
    GitHubMainSyncs => "github_main_syncs",
    GitHubReviewImports => "github_review_imports",
    GitHubRunImports => "github_run_imports",
    GitHubWebhookDeliveries => "github_webhook_deliveries",
    InviteEmails => "invite_emails",
    RequestDependencyDiffs => "request_dependency_diffs",
}

impl Wakeup {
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
    fn live(
        incarnation: &RepositoryIncarnation,
        version: u64,
        kind: RepoChangeKind,
        description: &'static str,
    ) -> Self {
        Self::Live {
            event: repo_event(incarnation, version, kind),
            description,
        }
    }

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

    pub(crate) fn home_invalidated(
        incarnation: &RepositoryIncarnation,
        personal_user_id: Option<&str>,
    ) -> Self {
        Self::live(
            incarnation,
            0,
            RepoChangeKind::HomeInvalidated {
                personal_user_id: personal_user_id.map(str::to_owned),
            },
            "home change",
        )
    }

    pub(crate) fn theme_invalidated(
        incarnation: &RepositoryIncarnation,
        personal_user_id: Option<&str>,
    ) -> Self {
        Self::live(
            incarnation,
            0,
            RepoChangeKind::ThemeInvalidated {
                personal_user_id: personal_user_id.map(str::to_owned),
            },
            "theme change",
        )
    }

    pub(crate) fn request_summary(
        incarnation: &RepositoryIncarnation,
        reason: RepoChangeReason,
    ) -> Self {
        Self::repo_change(incarnation, REQUEST_SUMMARY_REFRESH_VERSION, reason)
    }

    pub(crate) fn request_change(
        incarnation: &RepositoryIncarnation,
        view: &ViewId,
        reason: RepoChangeReason,
    ) -> Self {
        let kind = RepoChangeKind::RepositoryChanged {
            reason: reason.as_str().to_string(),
            request_view: Some(view.clone().into()),
        };
        Self::live(
            incarnation,
            REQUEST_SUMMARY_REFRESH_VERSION,
            kind,
            "request change",
        )
    }

    pub(crate) fn request_state(incarnation: &RepositoryIncarnation, request: &Request) -> Self {
        let kind = RepoChangeKind::RequestStateChanged {
            request_id: request.id.clone(),
            view: request.view.clone().into(),
        };
        Self::live(
            incarnation,
            REQUEST_SUMMARY_REFRESH_VERSION,
            kind,
            "request state",
        )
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
        let kind = RepoChangeKind::DependenciesChanged;
        Self::live(incarnation, version, kind, "dependency report change")
    }

    pub(crate) fn github_workflow_runs(incarnation: &RepositoryIncarnation) -> Self {
        let kind = RepoChangeKind::GitHubWorkflowRunsChanged;
        Self::live(incarnation, 0, kind, "GitHub workflow run")
    }

    pub(crate) fn github_workflow_run(
        incarnation: &RepositoryIncarnation,
        github_run_id: u64,
    ) -> Self {
        let kind = RepoChangeKind::GitHubWorkflowRunChanged { github_run_id };
        Self::live(incarnation, 0, kind, "GitHub workflow job")
    }

    pub(crate) fn github_workflow_runs_expired(incarnation: &RepositoryIncarnation) -> Self {
        let kind = RepoChangeKind::GitHubWorkflowRunsExpired;
        Self::live(incarnation, 0, kind, "GitHub workflow run retention")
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

    pub(crate) async fn after_commit_for_repo<I: IntoIterator<Item = AfterCommit>>(
        &self,
        repo_id: &str,
        effects: impl FnOnce(&RepositoryIncarnation) -> I,
    ) -> Result<(), crate::error::ApiError> {
        if let Some(incarnation) = self.repository_incarnation(repo_id).await? {
            self.after_commit(effects(&incarnation));
        }
        Ok(())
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
