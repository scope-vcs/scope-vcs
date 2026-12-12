use super::{
    AuthInvalidation,
    auth::load_user_by_id,
    auth_invalidations::notify_auth_invalidation,
    cli_auth_results::{CliSessionSummary, NewCliSession},
    entities,
};
use crate::db::{integer_columns::IntColExt, sql::PgConnExt};
use crate::error::PostgresError;
use scope_domain::account::{
    SessionIdentity,
    cli_auth::{CliSessionState, PresentedCliSessionToken, ProposedCliSessionTokenUse},
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseTransaction, EntityTrait,
    IntoActiveModel, QueryFilter, sea_query::Expr,
};

pub(super) async fn insert_cli_session_in_tx<C: sea_orm::ConnectionTrait>(
    conn: &C,
    user_id: &str,
    session: NewCliSession,
) -> Result<SessionIdentity, PostgresError> {
    let created_at_unix = session
        .created_at_unix
        .to_i64("CLI session creation time")?;
    entities::cli_session::Model {
        id: session.id,
        token_hash: session.token_hash,
        user_id: user_id.to_string(),
        label: session.label,
        created_at_unix,
        last_used_at_unix: None,
        expires_at_unix: session.expires_at_unix.to_i64("CLI session expiry")?,
        revoked_at_unix: None,
        token_issued_at_unix: created_at_unix,
    }
    .into_active_model()
    .insert(conn)
    .await?;
    let user = load_user_by_id(conn, user_id).await?;
    Ok(SessionIdentity::from(&user))
}

pub(super) async fn find_cli_session_by_token_hash<C: ConnectionTrait>(
    conn: &C,
    token_hash: &str,
) -> Result<Option<(entities::cli_session::Model, PresentedCliSessionToken)>, PostgresError> {
    use entities::cli_session::{Column, Entity};
    if let Some(session) = Entity::find()
        .filter(Column::TokenHash.eq(token_hash))
        .one(conn)
        .await?
    {
        return Ok(Some((session, PresentedCliSessionToken::Current)));
    }
    let Some(retired) = entities::cli_session_retired_token::Entity::find_by_id(token_hash)
        .one(conn)
        .await?
    else {
        return Ok(None);
    };
    let Some(session) = Entity::find_by_id(retired.session_id).one(conn).await? else {
        return Ok(None);
    };
    Ok(Some((
        session,
        PresentedCliSessionToken::Retired {
            retired_at_unix: retired
                .retired_at_unix
                .to_u64("CLI token retirement time")?,
        },
    )))
}

pub(super) async fn proposed_cli_token_use<C: ConnectionTrait>(
    conn: &C,
    session_id: &str,
    proposed_token_hash: &str,
) -> Result<ProposedCliSessionTokenUse, PostgresError> {
    if let Some(holder) = entities::cli_session::Entity::find()
        .filter(entities::cli_session::Column::TokenHash.eq(proposed_token_hash))
        .one(conn)
        .await?
    {
        return Ok(if holder.id == session_id {
            ProposedCliSessionTokenUse::CurrentForThisSession
        } else {
            ProposedCliSessionTokenUse::Taken
        });
    }
    let retired = entities::cli_session_retired_token::Entity::find_by_id(proposed_token_hash)
        .one(conn)
        .await?;
    Ok(match retired {
        Some(_) => ProposedCliSessionTokenUse::Taken,
        None => ProposedCliSessionTokenUse::Unused,
    })
}

pub(super) fn cli_session_state(
    session: &entities::cli_session::Model,
) -> Result<CliSessionState, PostgresError> {
    Ok(CliSessionState {
        expires_at_unix: session.expires_at_unix.to_u64("CLI session expiry")?,
        revoked: session.revoked_at_unix.is_some(),
        user_id: session.user_id.clone(),
        token_issued_at_unix: session
            .token_issued_at_unix
            .to_u64("CLI token issue time")?,
    })
}

pub(super) async fn rotate_cli_session_token(
    tx: &DatabaseTransaction,
    session: entities::cli_session::Model,
    new_token_hash: String,
    expires_at_unix: u64,
    now_unix: u64,
) -> Result<(), PostgresError> {
    use entities::cli_session::{Column, Entity};
    let now = now_unix.to_i64("current time")?;
    notify_auth_invalidation(
        tx,
        &AuthInvalidation::CliToken {
            token_hash: session.token_hash.clone(),
        },
    )
    .await?;
    entities::cli_session_retired_token::Model {
        token_hash: session.token_hash,
        session_id: session.id.clone(),
        retired_at_unix: now,
    }
    .into_active_model()
    .insert(tx)
    .await?;
    Entity::update_many()
        .filter(Column::Id.eq(session.id))
        .col_expr(Column::TokenHash, Expr::value(new_token_hash))
        .col_expr(Column::TokenIssuedAtUnix, Expr::value(now))
        .col_expr(
            Column::ExpiresAtUnix,
            Expr::value(expires_at_unix.to_i64("CLI session expiry")?),
        )
        .exec(tx)
        .await?;
    Ok(())
}

pub(super) async fn revoke_cli_session(
    tx: &DatabaseTransaction,
    session_id: &str,
    now_unix: u64,
) -> Result<(), PostgresError> {
    use entities::cli_session::{Column, Entity};
    Entity::update_many()
        .filter(Column::Id.eq(session_id))
        .filter(Column::RevokedAtUnix.is_null())
        .col_expr(
            Column::RevokedAtUnix,
            Expr::value(now_unix.to_i64("current time")?),
        )
        .exec(tx)
        .await?;
    notify_auth_invalidation(
        tx,
        &AuthInvalidation::CliSession {
            session_id: session_id.to_string(),
        },
    )
    .await
}

pub(super) fn cli_session_summary_from_model(
    session: entities::cli_session::Model,
) -> Result<CliSessionSummary, PostgresError> {
    Ok(CliSessionSummary {
        id: session.id,
        label: session.label,
        created_at_unix: session
            .created_at_unix
            .to_u64("CLI session creation time")?,
        last_used_at_unix: session
            .last_used_at_unix
            .to_u64("CLI session last use time")?,
        expires_at_unix: session.expires_at_unix.to_u64("CLI session expiry")?,
    })
}

const CLI_SESSION_ACTIVITY_INTERVAL_SECONDS: u64 = 60;

pub(super) fn cli_session_use_is_stale(
    last_used_at_unix: Option<i64>,
    now_unix: u64,
) -> Result<bool, PostgresError> {
    let threshold = now_unix
        .saturating_sub(CLI_SESSION_ACTIVITY_INTERVAL_SECONDS)
        .to_i64("CLI session activity threshold")?;
    Ok(last_used_at_unix.is_none_or(|last_used| last_used <= threshold))
}

pub(super) async fn record_cli_session_use<C: ConnectionTrait>(
    conn: &C,
    session_id: &str,
    now_unix: u64,
) -> Result<(), PostgresError> {
    conn.pg_run(
        "UPDATE scope_cli_sessions SET last_used_at_unix = $2
         WHERE id = $1 AND revoked_at_unix IS NULL AND expires_at_unix > $2
           AND (last_used_at_unix IS NULL OR last_used_at_unix <= $3)",
        [
            session_id.into(),
            now_unix.to_i64("CLI session activity time")?.into(),
            now_unix
                .saturating_sub(CLI_SESSION_ACTIVITY_INTERVAL_SECONDS)
                .to_i64("CLI session activity threshold")?
                .into(),
        ],
    )
    .await
}
