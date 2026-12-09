use super::UserAccount;
use crate::repository::{
    Repository,
    collaboration::{CollaborationState, normalize_repository_invite_email},
};

pub const CLERK_PROVIDER: &str = "clerk";

pub const CLERK_USER_DELETION_MAX_RETRY_SECS: u64 = 6 * 60 * 60;
pub const CLERK_USER_DELETION_TOMBSTONE_SECS: u64 = 24 * 60 * 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedRepositories {
    pub repository_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountDeletion {
    pub clerk_user_ids: Vec<String>,
}

pub fn delete_account<'a>(
    user: &UserAccount,
    owned: &[Repository],
    identities: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<AccountDeletion, SharedRepositories> {
    let mut shared = owned
        .iter()
        .filter(|repo| {
            repo.collaboration
                .members
                .iter()
                .any(|member| member.user_id != user.id)
        })
        .map(|repo| repo.record.id.clone())
        .collect::<Vec<_>>();
    if !shared.is_empty() {
        shared.sort();
        return Err(SharedRepositories {
            repository_ids: shared,
        });
    }
    Ok(AccountDeletion {
        clerk_user_ids: identities
            .into_iter()
            .filter(|(provider, _)| *provider == CLERK_PROVIDER)
            .map(|(_, subject)| subject.to_string())
            .collect(),
    })
}

pub fn forget_deleted_account(repo: &mut CollaborationState, user: &UserAccount) -> bool {
    let email = normalize_repository_invite_email(&user.email);
    let collaboration = &mut repo.collaboration;
    let before = (collaboration.members.len(), collaboration.invitations.len());
    collaboration
        .members
        .retain(|member| member.user_id != user.id);
    collaboration.invitations.retain(|invite| {
        invite.invited_email_normalized != email
            && invite.accepted_by_user_id.as_deref() != Some(user.id.as_str())
    });
    let changed = before != (collaboration.members.len(), collaboration.invitations.len());
    if changed {
        repo.record.bump_change_version();
    }
    changed
}

pub fn clerk_user_deletion_retry_at(attempts: u32, now_unix: u64) -> u64 {
    let delay = 30u64
        .saturating_mul(1u64 << attempts.min(20))
        .min(CLERK_USER_DELETION_MAX_RETRY_SECS);
    now_unix.saturating_add(delay)
}
