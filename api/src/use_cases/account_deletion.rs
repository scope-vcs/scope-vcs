use crate::after_commit::{AfterCommit, Wakeup};
use crate::{
    auth::random_token,
    clerk_backend::{CLERK_REQUEST_TIMEOUT, ClerkUserDeletion},
    error::ApiError,
    persistence::unix_now,
    repo_events::RepoChangeReason,
    state::AppState,
};
use scope_domain::account::UserAccount;
use scope_product_analytics::{EventSource, ProductEvent};

pub(crate) async fn delete_account(
    state: &AppState,
    user: &UserAccount,
    source: EventSource,
) -> Result<(), ApiError> {
    let deleted = state
        .metadata
        .auth()
        .delete_account(&user.id, unix_now()?)
        .await?;
    state
        .auth_cache
        .forget_user(&user.id, std::slice::from_ref(&user.email));
    state.after_commit([
        AfterCommit::Wake(Wakeup::ClerkUserDeletion),
        AfterCommit::Analytics(ProductEvent::account_deleted(&user.id).with_source(source)),
    ]);
    for repo in &deleted.deleted_repositories {
        state.after_commit([
            AfterCommit::repo_change(
                &repo.incarnation,
                repo.change_version,
                RepoChangeReason::RepoDeleted,
            ),
            AfterCommit::Analytics(
                ProductEvent::repository_deleted(&user.id, repo.incarnation.incarnation_id())
                    .with_source(source),
            ),
        ]);
    }
    for repo in &deleted.changed_repositories {
        state.after_commit([AfterCommit::repo_change(
            &repo.incarnation,
            repo.change_version,
            RepoChangeReason::MemberRemoved,
        )]);
    }
    for incarnation in &deleted.contributed_repositories {
        state.after_commit([AfterCommit::request_summary(
            incarnation,
            RepoChangeReason::ContributorDeleted,
        )]);
    }
    crate::use_cases::request_auto_merge::after_auto_merges_stopped(
        state,
        deleted.stopped_auto_merges,
    );
    Ok(())
}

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
