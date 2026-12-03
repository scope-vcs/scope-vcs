use super::{
    AuthStore, acquire_aggregate_lock,
    cli_auth_results::{
        CliSessionRotation, DeviceLoginPoll, NewCliSession, StartDeviceLoginCommand,
        VerifiedCliSession,
    },
    cli_sessions::{
        cli_session_state, cli_session_use_is_stale, find_cli_session_by_token_hash,
        insert_cli_session_in_tx, proposed_cli_token_use, record_cli_session_use,
        revoke_cli_session, rotate_cli_session_token,
    },
    entities,
    integer_columns::{i64_to_u64, u64_to_i64},
};
use crate::error::PostgresError;
use scope_domain::{
    account::SessionIdentity, account::UserAccount, account::cli_auth as cli_auth_rules,
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, IntoActiveModel, PaginatorTrait, QueryFilter,
    TransactionTrait, sea_query::Expr,
};
use std::collections::{BTreeMap, BTreeSet};

impl AuthStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "users_by_ids"))]
    pub async fn users_by_ids(
        &self,
        user_ids: impl IntoIterator<Item = String>,
    ) -> Result<BTreeMap<String, UserAccount>, PostgresError> {
        load_users_by_ids(self.db.as_ref(), user_ids).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "start_cli_device_login"))]
    pub async fn start_cli_device_login(
        &self,
        command: StartDeviceLoginCommand,
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        let tx = self.db.begin().await?;
        acquire_aggregate_lock(&tx, "cli-auth", "start").await?;
        cleanup_expired_cli_rows(&tx, now_unix).await?;
        enforce_device_login_start_limits(&tx, now_unix).await?;
        entities::cli_device_login::Model {
            device_code_hash: command.device_code_hash,
            user_code_hash: command.user_code_hash,
            created_at_unix: u64_to_i64(command.created_at_unix, "CLI login creation time")?,
            expires_at_unix: u64_to_i64(command.expires_at_unix, "CLI login expiry")?,
            completed_user_id: None,
            completed_at_unix: None,
            consumed_at_unix: None,
        }
        .into_active_model()
        .insert(&tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "complete_cli_device_login_by_user_code_hash"))]
    pub async fn complete_cli_device_login_by_user_code_hash(
        &self,
        user_code_hash: &str,
        user: &UserAccount,
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        let user_id = user.id.clone();
        let tx = self.db.begin().await?;
        acquire_aggregate_lock(&tx, "cli-device-user-code", user_code_hash).await?;

        let Some(login) = entities::cli_device_login::Entity::find()
            .filter(entities::cli_device_login::Column::UserCodeHash.eq(user_code_hash))
            .one(&tx)
            .await?
        else {
            return Err(PostgresError::not_found("CLI login code not found"));
        };

        match cli_auth_rules::decide_device_login_completion(
            cli_auth_rules::DeviceLoginCompletionState {
                expires_at_unix: i64_to_u64(login.expires_at_unix, "CLI login expiry")?,
                completed: login.completed_user_id.is_some(),
            },
            now_unix,
        )? {
            cli_auth_rules::DeviceLoginCompletionDecision::Expired => {
                return Err(PostgresError::conflict("CLI login code expired"));
            }
            cli_auth_rules::DeviceLoginCompletionDecision::Complete => {}
        }

        cleanup_expired_cli_rows(&tx, now_unix).await?;
        entities::cli_device_login::Entity::update_many()
            .filter(entities::cli_device_login::Column::DeviceCodeHash.eq(login.device_code_hash))
            .col_expr(
                entities::cli_device_login::Column::CompletedUserId,
                Expr::value(user_id),
            )
            .col_expr(
                entities::cli_device_login::Column::CompletedAtUnix,
                Expr::value(u64_to_i64(now_unix, "current time")?),
            )
            .exec(&tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "poll_cli_device_login_by_hash"))]
    pub async fn poll_cli_device_login_by_hash(
        &self,
        device_code_hash: &str,
        session: NewCliSession,
        now_unix: u64,
    ) -> Result<DeviceLoginPoll, PostgresError> {
        let tx = self.db.begin().await?;
        acquire_aggregate_lock(&tx, "cli-device-code", device_code_hash).await?;

        let Some(login) = entities::cli_device_login::Entity::find_by_id(device_code_hash)
            .one(&tx)
            .await?
        else {
            return Err(PostgresError::not_found("CLI device login not found"));
        };
        match cli_auth_rules::decide_device_login_poll(
            cli_auth_rules::DeviceLoginPollState {
                expires_at_unix: i64_to_u64(login.expires_at_unix, "CLI login expiry")?,
                consumed: login.consumed_at_unix.is_some(),
                completed_user_id: login.completed_user_id.clone(),
            },
            now_unix,
        )? {
            cli_auth_rules::DeviceLoginPollDecision::Expired => {
                Err(PostgresError::conflict("CLI device login expired"))
            }
            cli_auth_rules::DeviceLoginPollDecision::Pending { expires_at_unix } => {
                tx.commit().await?;
                Ok(DeviceLoginPoll::Pending { expires_at_unix })
            }
            cli_auth_rules::DeviceLoginPollDecision::Complete { user_id } => {
                cleanup_expired_cli_rows(&tx, now_unix).await?;
                let identity = insert_cli_session_in_tx(&tx, &user_id, session).await?;
                entities::cli_device_login::Entity::update_many()
                    .filter(
                        entities::cli_device_login::Column::DeviceCodeHash
                            .eq(login.device_code_hash),
                    )
                    .col_expr(
                        entities::cli_device_login::Column::ConsumedAtUnix,
                        Expr::value(u64_to_i64(now_unix, "current time")?),
                    )
                    .exec(&tx)
                    .await?;
                tx.commit().await?;
                Ok(DeviceLoginPoll::Complete { identity })
            }
        }
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "verify_cli_session_by_hash"))]
    pub async fn verify_cli_session_by_hash(
        &self,
        token_hash: &str,
        now_unix: u64,
    ) -> Result<VerifiedCliSession, PostgresError> {
        let Some((session, presented)) =
            find_cli_session_by_token_hash(self.db.as_ref(), token_hash).await?
        else {
            return Err(PostgresError::unauthenticated("invalid CLI token"));
        };
        let (user_id, token, valid_until_unix) = match cli_auth_rules::decide_cli_session_use(
            cli_session_state(&session)?,
            presented,
            now_unix,
        )? {
            cli_auth_rules::CliSessionUseDecision::Expired => {
                return Err(PostgresError::unauthenticated("CLI token expired"));
            }
            cli_auth_rules::CliSessionUseDecision::RevokeForReuse => {
                let tx = self.db.begin().await?;
                revoke_cli_session(&tx, &session.id, now_unix).await?;
                tx.commit().await?;
                return Err(reused_cli_token());
            }
            cli_auth_rules::CliSessionUseDecision::Active {
                user_id,
                token,
                valid_until_unix,
            } => (user_id, token, valid_until_unix),
        };
        let user = load_user_by_id(self.db.as_ref(), &user_id).await?;
        if cli_session_use_is_stale(session.last_used_at_unix, now_unix)? {
            record_cli_session_use(self.db.as_ref(), &session.id, now_unix).await?;
        }
        Ok(VerifiedCliSession {
            session_id: session.id,
            user,
            valid_until_unix,
            token_rotation_due: matches!(
                token,
                cli_auth_rules::ActiveCliSessionToken::Current { rotation_due: true }
            ),
        })
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "rotate_cli_session_by_hash"))]
    pub async fn rotate_cli_session_by_hash(
        &self,
        token_hash: &str,
        proposed_token_hash: String,
        now_unix: u64,
    ) -> Result<CliSessionRotation, PostgresError> {
        let tx = self.db.begin().await?;
        let (session, presented) = locked_cli_session_by_token_hash(&tx, token_hash).await?;
        let proposed = proposed_cli_token_use(&tx, &session.id, &proposed_token_hash).await?;
        match cli_auth_rules::decide_cli_session_rotation(
            cli_session_state(&session)?,
            presented,
            proposed,
            now_unix,
        )? {
            cli_auth_rules::CliSessionRotationDecision::Expired => {
                Err(PostgresError::unauthenticated("CLI token expired"))
            }
            cli_auth_rules::CliSessionRotationDecision::RevokeForReuse => {
                revoke_cli_session(&tx, &session.id, now_unix).await?;
                tx.commit().await?;
                Err(reused_cli_token())
            }
            cli_auth_rules::CliSessionRotationDecision::Rotate {
                user_id,
                expires_at_unix,
            } => {
                rotate_cli_session_token(
                    &tx,
                    session,
                    proposed_token_hash,
                    expires_at_unix,
                    now_unix,
                )
                .await?;
                let user = load_user_by_id(&tx, &user_id).await?;
                tx.commit().await?;
                Ok(CliSessionRotation {
                    identity: SessionIdentity::from(&user),
                    expires_at_unix,
                })
            }
            cli_auth_rules::CliSessionRotationDecision::AlreadyRotated {
                user_id,
                expires_at_unix,
            } => {
                let user = load_user_by_id(&tx, &user_id).await?;
                Ok(CliSessionRotation {
                    identity: SessionIdentity::from(&user),
                    expires_at_unix,
                })
            }
        }
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "revoke_cli_session_by_hash"))]
    pub async fn revoke_cli_session_by_hash(
        &self,
        token_hash: &str,
        now_unix: u64,
    ) -> Result<String, PostgresError> {
        let tx = self.db.begin().await?;
        let (session, presented) = locked_cli_session_by_token_hash(&tx, token_hash).await?;
        let decision = cli_auth_rules::decide_cli_session_revoke(
            i64_to_u64(session.expires_at_unix, "CLI session expiry")?,
            presented,
            now_unix,
        );
        let outcome = match decision {
            cli_auth_rules::CliSessionRevokeDecision::Expired => {
                return Err(PostgresError::unauthenticated("CLI token expired"));
            }
            cli_auth_rules::CliSessionRevokeDecision::Revoke => Ok(session.id.clone()),
            cli_auth_rules::CliSessionRevokeDecision::RevokeForReuse => Err(reused_cli_token()),
        };
        revoke_cli_session(&tx, &session.id, now_unix).await?;
        tx.commit().await?;
        outcome
    }
}

async fn locked_cli_session_by_token_hash(
    tx: &sea_orm::DatabaseTransaction,
    token_hash: &str,
) -> Result<
    (
        entities::cli_session::Model,
        cli_auth_rules::PresentedCliSessionToken,
    ),
    PostgresError,
> {
    let Some((session, _)) = find_cli_session_by_token_hash(tx, token_hash).await? else {
        return Err(PostgresError::unauthenticated("invalid CLI token"));
    };
    acquire_aggregate_lock(tx, "cli-session", &session.id).await?;
    find_cli_session_by_token_hash(tx, token_hash)
        .await?
        .ok_or_else(|| PostgresError::unauthenticated("invalid CLI token"))
}

fn reused_cli_token() -> PostgresError {
    PostgresError::cli_session_revoked_for_reuse(
        "CLI token was used after it was rotated; the CLI session is revoked",
    )
}

pub(super) async fn cleanup_expired_cli_rows<C>(
    conn: &C,
    now_unix: u64,
) -> Result<(), PostgresError>
where
    C: sea_orm::ConnectionTrait,
{
    let now_unix = u64_to_i64(now_unix, "current time")?;
    entities::cli_device_login::Entity::delete_many()
        .filter(entities::cli_device_login::Column::ExpiresAtUnix.lte(now_unix))
        .exec(conn)
        .await?;
    entities::cli_browser_login::Entity::delete_many()
        .filter(entities::cli_browser_login::Column::ExpiresAtUnix.lte(now_unix))
        .exec(conn)
        .await?;
    entities::cli_exchange_grant::Entity::delete_many()
        .filter(entities::cli_exchange_grant::Column::ExpiresAtUnix.lte(now_unix))
        .exec(conn)
        .await?;
    entities::cli_session::Entity::delete_many()
        .filter(entities::cli_session::Column::ExpiresAtUnix.lte(now_unix))
        .exec(conn)
        .await?;
    Ok(())
}

async fn enforce_device_login_start_limits<C>(conn: &C, now_unix: u64) -> Result<(), PostgresError>
where
    C: sea_orm::ConnectionTrait,
{
    let (pending_count, window_count) =
        login_start_counts::<entities::cli_device_login::Entity, _>(
            conn,
            entities::cli_device_login::Column::CreatedAtUnix,
            cli_auth_rules::device_login_start_window_start(now_unix),
        )
        .await?;
    Ok(cli_auth_rules::enforce_device_login_start_rate_limit(
        pending_count,
        window_count,
    )?)
}

pub(super) async fn login_start_counts<E, C>(
    conn: &C,
    created_at: E::Column,
    window_start_unix: u64,
) -> Result<(u64, u64), PostgresError>
where
    E: EntityTrait,
    E::Model: sea_orm::FromQueryResult + Send + Sync,
    C: sea_orm::ConnectionTrait,
{
    let pending_count = E::find().count(conn).await?;
    let window_start = u64_to_i64(window_start_unix, "login rate-limit window start")?;
    let window_count = E::find()
        .filter(created_at.gte(window_start))
        .count(conn)
        .await?;
    Ok((pending_count, window_count))
}

pub(super) async fn load_users_by_ids<C>(
    conn: &C,
    user_ids: impl IntoIterator<Item = String>,
) -> Result<BTreeMap<String, UserAccount>, PostgresError>
where
    C: sea_orm::ConnectionTrait,
{
    let user_ids = user_ids.into_iter().collect::<BTreeSet<_>>();
    if user_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    Ok(entities::user::Entity::find()
        .filter(entities::user::Column::Id.is_in(user_ids))
        .all(conn)
        .await?
        .into_iter()
        .map(|row| {
            let user = row.into_domain();
            (user.id.clone(), user)
        })
        .collect())
}

pub(super) async fn load_user_by_id<C>(
    conn: &C,
    user_id: &str,
) -> Result<UserAccount, PostgresError>
where
    C: sea_orm::ConnectionTrait,
{
    Ok(entities::user::Entity::find_by_id(user_id.to_string())
        .one(conn)
        .await?
        .ok_or_else(|| PostgresError::internal_message("signed-in user was not persisted"))?
        .into_domain())
}
