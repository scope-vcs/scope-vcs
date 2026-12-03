use crate::after_commit::{AfterCommit, Wakeup};
use crate::{
    error::ApiError, persistence::unix_now, repo_events::RepoChangeReason, state::AppState,
    use_cases::content_cleanup::best_effort_drain_pending_repo_storage_deletions,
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
    best_effort_drain_pending_repo_storage_deletions(state).await;
    Ok(())
}
