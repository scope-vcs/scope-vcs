use super::*;
use crate::db::integer_columns::IntColExt;

pub(crate) mod repository_member {
    use super::*;

    define_entity!("scope_repository_members" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub repo_id: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub user_id: String,
        pub permissions: Json,
        pub created_at_unix: i64,
        pub updated_at_unix: i64,
    });

    impl Model {
        pub(crate) fn from_domain(member: &RepositoryMember) -> Result<Self, PostgresError> {
            Ok(Self {
                repo_id: member.repo_id.clone(),
                user_id: member.user_id.clone(),
                permissions: encode_json(&member.permissions)?,
                created_at_unix: member
                    .created_at_unix
                    .to_i64("repository member creation time")?,
                updated_at_unix: member
                    .updated_at_unix
                    .to_i64("repository member update time")?,
            })
        }

        pub(crate) fn try_into_domain(self) -> Result<RepositoryMember, PostgresError> {
            Ok(RepositoryMember {
                repo_id: self.repo_id,
                user_id: self.user_id,
                permissions: decode_json::<RepositoryMemberPermissions>(self.permissions)?,
                created_at_unix: self
                    .created_at_unix
                    .to_u64("repository member creation time")?,
                updated_at_unix: self
                    .updated_at_unix
                    .to_u64("repository member update time")?,
            })
        }
    }
}
pub(crate) mod repository_invite {
    use super::*;

    define_entity!("scope_repository_invites" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub repo_id: String,
        pub invited_email: String,
        pub invited_email_normalized: String,
        pub permissions: Json,
        pub invited_by_user_id: String,
        pub created_at_unix: i64,
        pub updated_at_unix: i64,
        pub expires_at_unix: i64,
        pub accepted_by_user_id: Option<String>,
        pub accepted_at_unix: Option<i64>,
        pub revoked_at_unix: Option<i64>,
    });

    impl Model {
        pub(crate) fn from_domain(invite: &RepositoryInvite) -> Result<Self, PostgresError> {
            Ok(Self {
                id: invite.id.clone(),
                repo_id: invite.repo_id.clone(),
                invited_email: invite.invited_email.clone(),
                invited_email_normalized: invite.invited_email_normalized.clone(),
                permissions: encode_json(&invite.permissions)?,
                invited_by_user_id: invite.invited_by_user_id.clone(),
                created_at_unix: invite
                    .created_at_unix
                    .to_i64("repository invite creation time")?,
                updated_at_unix: invite
                    .updated_at_unix
                    .to_i64("repository invite update time")?,
                expires_at_unix: invite
                    .expires_at_unix
                    .to_i64("repository invite expiry time")?,
                accepted_by_user_id: invite.accepted_by_user_id.clone(),
                accepted_at_unix: invite
                    .accepted_at_unix
                    .to_i64("repository invite acceptance time")?,
                revoked_at_unix: invite
                    .revoked_at_unix
                    .to_i64("repository invite revocation time")?,
            })
        }

        pub(crate) fn try_into_domain(
            self,
            link_hashes: Vec<String>,
        ) -> Result<RepositoryInvite, PostgresError> {
            Ok(RepositoryInvite {
                id: self.id,
                repo_id: self.repo_id,
                invited_email: self.invited_email,
                invited_email_normalized: self.invited_email_normalized,
                permissions: decode_json::<RepositoryMemberPermissions>(self.permissions)?,
                invited_by_user_id: self.invited_by_user_id,
                link_hashes,
                created_at_unix: self
                    .created_at_unix
                    .to_u64("repository invite creation time")?,
                updated_at_unix: self
                    .updated_at_unix
                    .to_u64("repository invite update time")?,
                expires_at_unix: self
                    .expires_at_unix
                    .to_u64("repository invite expiry time")?,
                accepted_by_user_id: self.accepted_by_user_id,
                accepted_at_unix: self
                    .accepted_at_unix
                    .to_u64("repository invite acceptance time")?,
                revoked_at_unix: self
                    .revoked_at_unix
                    .to_u64("repository invite revocation time")?,
            })
        }
    }
}
pub(crate) mod repository_invite_link {
    use super::*;

    define_entity!("scope_repository_invite_links" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub token_hash: String,
        pub invite_id: String,
    });
}
pub(crate) mod repository_invite_email {
    use super::*;
    use scope_domain::repo_invite_email::{RepositoryInviteEmail, RepositoryInviteEmailState};

    define_entity!("scope_repository_invite_emails" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub invite_id: Option<String>,
        pub requested_by_user_id: String,
        pub state: String,
        pub attempts: i32,
        pub next_attempt_at_unix: i64,
        pub claim_token: Option<String>,
        pub claim_expires_at_unix: Option<i64>,
        pub provider_message_id: Option<String>,
        pub last_error: Option<String>,
        pub created_at_unix: i64,
        pub updated_at_unix: i64,
    });

    pub(crate) fn state_name(state: RepositoryInviteEmailState) -> &'static str {
        match state {
            RepositoryInviteEmailState::Queued => "Queued",
            RepositoryInviteEmailState::Sent => "Sent",
            RepositoryInviteEmailState::Failed => "Failed",
        }
    }

    impl Model {
        pub(crate) fn try_into_domain(self) -> Result<RepositoryInviteEmail, PostgresError> {
            let state = match self.state.as_str() {
                "Queued" => RepositoryInviteEmailState::Queued,
                "Sent" => RepositoryInviteEmailState::Sent,
                "Failed" => RepositoryInviteEmailState::Failed,
                other => {
                    return Err(PostgresError::internal_message(format!(
                        "unknown repository invite email state {other}"
                    )));
                }
            };
            Ok(RepositoryInviteEmail {
                id: self.id,
                invite_id: self
                    .invite_id
                    .ok_or_else(|| PostgresError::internal_message("invite email has no invite"))?,
                requested_by_user_id: self.requested_by_user_id,
                state,
                attempts: u32::try_from(self.attempts).map_err(PostgresError::internal)?,
                created_at_unix: self.created_at_unix.to_u64("invite email creation time")?,
                updated_at_unix: self.updated_at_unix.to_u64("invite email update time")?,
            })
        }
    }
}
