use crate::requests::github_retry_at;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitHubWebhookDeliveryFailure {
    RateLimited { reset_at_unix: u64 },
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitHubWebhookDeliveryFinish {
    Done,
    RetryAt(u64),
    RetryUncountedAt(u64),
    GaveUp,
}

impl GitHubWebhookDeliveryFinish {
    pub fn after_failure(
        attempts: u32,
        failure: GitHubWebhookDeliveryFailure,
        now_unix: u64,
    ) -> Self {
        match failure {
            GitHubWebhookDeliveryFailure::RateLimited { reset_at_unix } => {
                Self::RetryUncountedAt(reset_at_unix.max(now_unix.saturating_add(1)))
            }
            GitHubWebhookDeliveryFailure::Failed => {
                github_retry_at(attempts, now_unix).map_or(Self::GaveUp, Self::RetryAt)
            }
        }
    }
}
