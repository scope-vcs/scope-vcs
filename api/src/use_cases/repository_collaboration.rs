use crate::after_commit::AfterCommit;
use crate::{error::ApiError, repo_events::RepoChangeReason, state::AppState};
use scope_domain::{
    account::UserAccount, repo_collaboration::AcceptRepositoryInviteOutcome,
    repository::access::RepositoryAccessContext,
};
use scope_postgres::db::RepositoryCollaborationMutation;
use scope_product_analytics::{EventSource, InviteKind, ProductEvent};

pub(crate) async fn accept_repository_invite(
    state: &AppState,
    token_hash: &str,
    user: UserAccount,
    now_unix: u64,
    source: EventSource,
) -> Result<(RepositoryAccessContext, AcceptRepositoryInviteOutcome), ApiError> {
    let (repo, outcome) = state
        .metadata
        .repositories()
        .accept_repository_invite(token_hash, user.clone(), now_unix)
        .await?;
    if matches!(outcome, AcceptRepositoryInviteOutcome::Accepted(_)) {
        state.after_commit([AfterCommit::Analytics(
            ProductEvent::repository_invite_accepted(&user.id, &repo.record.incarnation_id)
                .with_source(source),
        )]);
    }
    Ok((repo, outcome))
}

pub(crate) fn record_invite_created<T>(
    state: &AppState,
    mutation: &RepositoryCollaborationMutation<T>,
    actor_user_id: &str,
    kind: InviteKind,
    source: EventSource,
) {
    state.after_commit([AfterCommit::Analytics(
        ProductEvent::repository_invite_created(
            actor_user_id,
            mutation.incarnation.incarnation_id(),
            kind,
        )
        .with_source(source),
    )]);
}

pub(crate) fn map_committed_mutation<T, U>(
    mutation: RepositoryCollaborationMutation<T>,
    map: impl FnOnce(T) -> U,
) -> RepositoryCollaborationMutation<U> {
    RepositoryCollaborationMutation {
        incarnation: mutation.incarnation,
        change_version: mutation.change_version,
        value: map(mutation.value),
    }
}

pub(crate) async fn publish_committed_mutation<T>(
    state: &AppState,
    mutation: RepositoryCollaborationMutation<T>,
    reason: RepoChangeReason,
) -> T {
    state.after_commit([AfterCommit::repo_change(
        &mutation.incarnation,
        mutation.change_version,
        reason,
    )]);
    mutation.value
}
