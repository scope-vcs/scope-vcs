use super::*;

pub(crate) mod user {
    use super::*;

    define_entity!("scope_users" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        #[sea_orm(unique)]
        pub handle: String,
        #[sea_orm(unique)]
        pub email: String,
        pub email_verified: bool,
    });

    impl Model {
        pub(crate) fn from_domain(user: &UserAccount) -> Self {
            Self {
                id: user.id.clone(),
                handle: user.handle.clone(),
                email: user.email.clone(),
                email_verified: user.email_verified,
            }
        }

        pub(crate) fn into_domain(self) -> UserAccount {
            UserAccount {
                id: self.id,
                handle: self.handle,
                email: self.email,
                email_verified: self.email_verified,
            }
        }
    }
}
pub(crate) mod auth_identity {
    use super::*;

    define_entity!("scope_auth_identities" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub provider: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub subject: String,
        pub user_id: String,
    });
}
pub(crate) mod clerk_user_deletion {
    use super::*;

    define_entity!("scope_clerk_user_deletions" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub clerk_user_id: String,
        pub attempts: i32,
        pub next_attempt_at_unix: i64,
        pub claim_token: Option<String>,
        pub claim_expires_at_unix: Option<i64>,
        pub last_error: Option<String>,
        pub created_at_unix: i64,
        pub completed_at_unix: Option<i64>,
    });
}
pub(crate) mod cli_device_login {
    use super::*;

    define_entity!("scope_cli_device_logins" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub device_code_hash: String,
        #[sea_orm(unique)]
        pub user_code_hash: String,
        pub created_at_unix: i64,
        pub expires_at_unix: i64,
        pub completed_user_id: Option<String>,
        pub completed_at_unix: Option<i64>,
        pub consumed_at_unix: Option<i64>,
    });
}
pub(crate) mod cli_browser_login {
    use super::*;

    define_entity!("scope_cli_browser_logins" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub request_id: String,
        pub request_secret_hash: String,
        pub callback_url: String,
        pub callback_code_hash: Option<String>,
        pub created_at_unix: i64,
        pub expires_at_unix: i64,
        pub completed_user_id: Option<String>,
        pub completed_at_unix: Option<i64>,
        pub consumed_at_unix: Option<i64>,
    });
}
pub(crate) mod cli_exchange_grant {
    use super::*;

    define_entity!("scope_cli_exchange_grants" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub grant_hash: String,
        pub user_id: String,
        pub created_at_unix: i64,
        pub expires_at_unix: i64,
        pub consumed_at_unix: Option<i64>,
    });
}
pub(crate) mod cli_session {
    use super::*;

    define_entity!("scope_cli_sessions" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        #[sea_orm(unique)]
        pub token_hash: String,
        pub user_id: String,
        pub label: String,
        pub created_at_unix: i64,
        pub last_used_at_unix: Option<i64>,
        pub expires_at_unix: i64,
        pub revoked_at_unix: Option<i64>,
        pub token_issued_at_unix: i64,
    });
}

pub(crate) mod cli_session_retired_token {
    use super::*;

    define_entity!("scope_cli_session_retired_tokens" {
        #[sea_orm(primary_key, auto_increment = false)]
        pub token_hash: String,
        pub session_id: String,
        pub retired_at_unix: i64,
    });
}
