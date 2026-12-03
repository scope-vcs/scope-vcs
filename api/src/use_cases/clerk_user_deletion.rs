use crate::after_commit::Wakeup;
use crate::background_work::{BackgroundLoop, BackgroundWork, Cadence, Readiness};
use crate::{
    auth::tokens::random_token,
    clerk_backend::{CLERK_REQUEST_TIMEOUT, ClerkUserDeletion},
    error::ApiError,
    persistence::unix_now,
    state::AppState,
};
use std::time::Duration;

const POLL_INTERVAL: Duration = Duration::from_secs(30);
const BATCH_SIZE: u64 = 5;

const CLAIM_LEASE_SECS: u64 = BATCH_SIZE * CLERK_REQUEST_TIMEOUT.as_secs() + 60;

type Clock<'a> = &'a (dyn Fn() -> Result<u64, ApiError> + Sync);

pub(crate) async fn delete_due_clerk_users(
    state: &AppState,
    current_time: Clock<'_>,
) -> Result<usize, ApiError> {
    let claim_token = random_token(
        "clerk_user_deletion_claim_",
        "failed to generate claim token",
    )?;
    let now = current_time()?;
    let auth = state.metadata.auth();
    auth.purge_completed_clerk_user_deletions(now).await?;
    let claimed = auth
        .claim_due_clerk_user_deletions(&claim_token, now, now + CLAIM_LEASE_SECS, BATCH_SIZE)
        .await?;
    for clerk_user_id in &claimed {
        let recorded = match state.clerk_backend.delete_user(clerk_user_id).await {
            ClerkUserDeletion::Deleted => {
                auth.complete_clerk_user_deletion(clerk_user_id, &claim_token, current_time()?)
                    .await
            }
            ClerkUserDeletion::Retry(error) => {
                tracing::warn!(%clerk_user_id, %error, "Clerk user deletion failed; retrying later");
                auth.retry_clerk_user_deletion(clerk_user_id, &claim_token, &error, current_time()?)
                    .await
            }
        };
        if let Err(error) = recorded {
            tracing::warn!(
                %clerk_user_id,
                error = %error.message,
                "Clerk user deletion attempt could not be recorded; its claim will lapse"
            );
        }
    }
    Ok(claimed.len())
}

impl BackgroundWork {
    pub(crate) fn start_clerk_user_deletion(&mut self) {
        self.spawn(
            BackgroundLoop {
                name: "Clerk user deletion pass",
                cadence: Cadence::AfterPass {
                    delay: POLL_INTERVAL,
                    wakeup: Some(Wakeup::ClerkUserDeletion),
                },
                readiness: Readiness::SchemaRequired,
            },
            |state| async move { delete_due_clerk_users(&state, &unix_now).await },
        );
    }
}
