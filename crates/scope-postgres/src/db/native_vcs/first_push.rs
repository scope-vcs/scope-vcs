use super::{commit::NativeCommit, github_sync::main_position};
use crate::{db::git_push_reads::git_push_state_for_id, error::PostgresError};
use scope_domain::{
    policy::ScopePath,
    repo_control::{ROOT_AGENT_INSTRUCTIONS, is_request_protected_path},
    repository::access::MainPushMode,
};
use sea_orm::DatabaseTransaction;

pub(super) fn only_path(commit: &NativeCommit) -> Option<&ScopePath> {
    commit
        .zones
        .iter()
        .flat_map(|zone| &zone.ops)
        .map(|op| op.path())
        .find(|path| path.as_str() != ROOT_AGENT_INSTRUCTIONS && is_request_protected_path(path))
}

pub(super) async fn require(
    tx: &DatabaseTransaction,
    commit: &NativeCommit,
    path: Option<&ScopePath>,
) -> Result<(), PostgresError> {
    let Some(path) = path else {
        return Ok(());
    };
    let owner_awaits = git_push_state_for_id(tx, &commit.repo_id, &commit.author_id)
        .await?
        .is_some_and(|state| {
            state
                .access
                .main_push_mode(state.lifecycle_state, state.repo_config.views())
                == MainPushMode::FirstPush
        });
    if owner_awaits && main_position(tx, &commit.repo_id).await?.repo_seq == 0 {
        return Ok(());
    }
    Err(PostgresError::conflict(format!(
        "{path} can only come in with the owner's first push, and this repository already has files; leave it out and push again"
    )))
}
