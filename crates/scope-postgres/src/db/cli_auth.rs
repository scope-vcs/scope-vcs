use super::cli_sessions::{cli_session_summary_from_model, insert_cli_session_in_tx};
use super::{
    AuthInvalidation, AuthStore, acquire_aggregate_lock,
    auth::{cleanup_expired_cli_rows, login_start_counts},
    auth_invalidations::notify_auth_invalidation,
    entities,
};
use crate::db::sql::IntColExt;
use crate::error::PostgresError;
use scope_domain::{
    account::SessionIdentity, account::UserAccount, account::cli_auth as cli_auth_rules,
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, IntoActiveModel, QueryFilter, QueryOrder,
    TransactionTrait, sea_query::Expr,
};

impl AuthStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "start_cli_browser_login"))]
    pub async fn start_cli_browser_login(
        &self,
        command: StartBrowserLoginCommand,
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        let row = entities::cli_browser_login::Model {
            request_id: command.request_id,
            request_secret_hash: command.request_secret_hash,
            callback_url: command.callback_url,
            callback_code_hash: None,
            created_at_unix: command.created_at_unix.to_i64("CLI login creation time")?,
            expires_at_unix: command.expires_at_unix.to_i64("CLI login expiry")?,
            completed_user_id: None,
            completed_at_unix: None,
            consumed_at_unix: None,
        };
        let tx = self.db.begin().await?;
        acquire_aggregate_lock(&tx, "cli-auth", "start").await?;
        cleanup_expired_cli_rows(&tx, now_unix).await?;
        enforce_browser_login_start_limits(&tx, now_unix).await?;
        row.into_active_model().insert(&tx).await?;
        tx.commit().await?;
        Ok(())
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "complete_cli_browser_login"))]
    pub async fn complete_cli_browser_login(
        &self,
        request_id: &str,
        callback_code_hash: String,
        user: &UserAccount,
        now_unix: u64,
    ) -> Result<BrowserLoginCompletion, PostgresError> {
        use entities::cli_browser_login::{Column, Entity};
        let user_id = user.id.clone();
        let tx = self.db.begin().await?;
        acquire_aggregate_lock(&tx, "cli-browser-request", request_id).await?;
        let Some(login) = Entity::find_by_id(request_id).one(&tx).await? else {
            return Err(PostgresError::not_found("CLI browser login not found"));
        };
        match cli_auth_rules::decide_browser_login_completion(
            cli_auth_rules::BrowserLoginCompletionState {
                expires_at_unix: login.expires_at_unix.to_u64("CLI login expiry")?,
                consumed: login.consumed_at_unix.is_some(),
                completed: login.completed_user_id.is_some() || login.callback_code_hash.is_some(),
            },
            now_unix,
        )? {
            cli_auth_rules::BrowserLoginCompletionDecision::Expired => {
                return Err(PostgresError::conflict("CLI browser login expired"));
            }
            cli_auth_rules::BrowserLoginCompletionDecision::Complete => {}
        }

        Entity::update_many()
            .filter(Column::RequestId.eq(request_id))
            .col_expr(Column::CallbackCodeHash, Expr::value(callback_code_hash))
            .col_expr(Column::CompletedUserId, Expr::value(user_id))
            .col_expr(
                Column::CompletedAtUnix,
                Expr::value(now_unix.to_i64("current time")?),
            )
            .exec(&tx)
            .await?;
        tx.commit().await?;
        Ok(BrowserLoginCompletion {
            request_id: request_id.to_string(),
            callback_url: login.callback_url,
        })
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "exchange_cli_browser_login"))]
    pub async fn exchange_cli_browser_login(
        &self,
        request_id: &str,
        request_secret_hash: &str,
        callback_code_hash: &str,
        session: NewCliSession,
        now_unix: u64,
    ) -> Result<SessionIdentity, PostgresError> {
        use entities::cli_browser_login::{Column, Entity};
        let tx = self.db.begin().await?;
        acquire_aggregate_lock(&tx, "cli-browser-request", request_id).await?;
        let Some(login) = Entity::find_by_id(request_id).one(&tx).await? else {
            return Err(PostgresError::not_found("CLI browser login not found"));
        };
        let user_id = match cli_auth_rules::decide_browser_login_exchange(
            cli_auth_rules::BrowserLoginExchangeState {
                expires_at_unix: login.expires_at_unix.to_u64("CLI login expiry")?,
                consumed: login.consumed_at_unix.is_some(),
                request_secret_hash: login.request_secret_hash.clone(),
                callback_code_hash: login.callback_code_hash.clone(),
                completed_user_id: login.completed_user_id.clone(),
            },
            now_unix,
            request_secret_hash,
            callback_code_hash,
        )? {
            cli_auth_rules::BrowserLoginExchangeDecision::Expired => {
                return Err(PostgresError::conflict("CLI browser login expired"));
            }
            cli_auth_rules::BrowserLoginExchangeDecision::Complete { user_id } => user_id,
        };

        Entity::update_many()
            .filter(Column::RequestId.eq(request_id))
            .col_expr(
                Column::ConsumedAtUnix,
                Expr::value(now_unix.to_i64("current time")?),
            )
            .exec(&tx)
            .await?;
        let identity = insert_cli_session_in_tx(&tx, &user_id, session).await?;
        tx.commit().await?;
        Ok(identity)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "create_cli_exchange_grant"))]
    pub async fn create_cli_exchange_grant(
        &self,
        command: CreateCliExchangeGrantCommand,
        user: &UserAccount,
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        let row = entities::cli_exchange_grant::Model {
            grant_hash: command.grant_hash,
            user_id: user.id.clone(),
            created_at_unix: command.created_at_unix.to_i64("CLI login creation time")?,
            expires_at_unix: command.expires_at_unix.to_i64("CLI login expiry")?,
            consumed_at_unix: None,
        };
        let tx = self.db.begin().await?;
        acquire_aggregate_lock(&tx, "cli-exchange-grant", &row.grant_hash).await?;
        cleanup_expired_cli_rows(&tx, now_unix).await?;
        row.into_active_model().insert(&tx).await?;
        tx.commit().await?;
        Ok(())
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "exchange_cli_grant_by_hash"))]
    pub async fn exchange_cli_grant_by_hash(
        &self,
        grant_hash: &str,
        session: NewCliSession,
        now_unix: u64,
    ) -> Result<SessionIdentity, PostgresError> {
        use entities::cli_exchange_grant::{Column, Entity};
        let tx = self.db.begin().await?;
        acquire_aggregate_lock(&tx, "cli-exchange-grant", grant_hash).await?;
        let Some(grant) = Entity::find_by_id(grant_hash).one(&tx).await? else {
            return Err(PostgresError::unauthenticated("invalid CLI exchange token"));
        };
        let user_id = match cli_auth_rules::decide_cli_exchange_grant(
            cli_auth_rules::CliExchangeGrantState {
                expires_at_unix: grant.expires_at_unix.to_u64("CLI exchange grant expiry")?,
                consumed: grant.consumed_at_unix.is_some(),
                user_id: grant.user_id.clone(),
            },
            now_unix,
        )? {
            cli_auth_rules::CliExchangeGrantDecision::Expired => {
                return Err(PostgresError::conflict("CLI exchange token expired"));
            }
            cli_auth_rules::CliExchangeGrantDecision::Complete { user_id } => user_id,
        };

        Entity::update_many()
            .filter(Column::GrantHash.eq(grant.grant_hash.clone()))
            .col_expr(
                Column::ConsumedAtUnix,
                Expr::value(now_unix.to_i64("current time")?),
            )
            .exec(&tx)
            .await?;
        let identity = insert_cli_session_in_tx(&tx, &user_id, session).await?;
        tx.commit().await?;
        Ok(identity)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "list_cli_sessions_for_user"))]
    pub async fn list_cli_sessions_for_user(
        &self,
        user: &UserAccount,
        now_unix: u64,
    ) -> Result<Vec<CliSessionSummary>, PostgresError> {
        use entities::cli_session::{Column, Entity};
        let user_id = user.id.clone();
        let tx = self.db.begin().await?;
        let sessions = Entity::find()
            .filter(Column::UserId.eq(user_id))
            .filter(Column::RevokedAtUnix.is_null())
            .filter(Column::ExpiresAtUnix.gt(now_unix.to_i64("current time")?))
            .order_by_desc(Column::CreatedAtUnix)
            .all(&tx)
            .await?
            .into_iter()
            .map(cli_session_summary_from_model)
            .collect::<Result<Vec<_>, _>>()?;
        tx.commit().await?;
        Ok(sessions)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "revoke_cli_session_for_user"))]
    pub async fn revoke_cli_session_for_user(
        &self,
        user: &UserAccount,
        session_id: &str,
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        use entities::cli_session::{Column, Entity};
        let user_id = user.id.clone();
        let tx = self.db.begin().await?;
        acquire_aggregate_lock(&tx, "cli-session", session_id).await?;
        cleanup_expired_cli_rows(&tx, now_unix).await?;
        let result = Entity::update_many()
            .filter(Column::Id.eq(session_id))
            .filter(Column::UserId.eq(user_id))
            .filter(Column::RevokedAtUnix.is_null())
            .col_expr(
                Column::RevokedAtUnix,
                Expr::value(now_unix.to_i64("current time")?),
            )
            .exec(&tx)
            .await?;
        if result.rows_affected > 0 {
            notify_auth_invalidation(
                &tx,
                &AuthInvalidation::CliSession {
                    session_id: session_id.to_string(),
                },
            )
            .await?;
        }
        tx.commit().await?;
        if result.rows_affected == 0 {
            return Err(PostgresError::not_found("CLI session not found"));
        }
        Ok(())
    }
}

async fn enforce_browser_login_start_limits<C: sea_orm::ConnectionTrait>(
    conn: &C,
    now_unix: u64,
) -> Result<(), PostgresError> {
    let (pending_count, window_count) =
        login_start_counts::<entities::cli_browser_login::Entity, _>(
            conn,
            entities::cli_browser_login::Column::CreatedAtUnix,
            cli_auth_rules::browser_login_start_window_start(now_unix),
        )
        .await?;
    Ok(cli_auth_rules::enforce_browser_login_start_rate_limit(
        pending_count,
        window_count,
    )?)
}

pub struct StartDeviceLoginCommand {
    pub device_code_hash: String,
    pub user_code_hash: String,
    pub created_at_unix: u64,
    pub expires_at_unix: u64,
}

pub enum DeviceLoginPoll {
    Pending { expires_at_unix: u64 },
    Complete { identity: SessionIdentity },
}

pub struct StartBrowserLoginCommand {
    pub request_id: String,
    pub request_secret_hash: String,
    pub callback_url: String,
    pub created_at_unix: u64,
    pub expires_at_unix: u64,
}

pub struct BrowserLoginCompletion {
    pub request_id: String,
    pub callback_url: String,
}

pub struct CreateCliExchangeGrantCommand {
    pub grant_hash: String,
    pub created_at_unix: u64,
    pub expires_at_unix: u64,
}

pub struct NewCliSession {
    pub id: String,
    pub token_hash: String,
    pub label: String,
    pub created_at_unix: u64,
    pub expires_at_unix: u64,
}

pub struct CliSessionSummary {
    pub id: String,
    pub label: String,
    pub created_at_unix: u64,
    pub last_used_at_unix: Option<u64>,
    pub expires_at_unix: u64,
}

pub struct VerifiedCliSession {
    pub session_id: String,
    pub user: UserAccount,
    pub valid_until_unix: u64,
    pub token_rotation_due: bool,
}

pub struct CliSessionRotation {
    pub identity: SessionIdentity,
    pub expires_at_unix: u64,
}
