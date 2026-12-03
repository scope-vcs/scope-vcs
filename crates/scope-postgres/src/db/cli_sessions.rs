use super::{
    AuthInvalidation,
    auth::load_user_by_id,
    auth_invalidations::notify_auth_invalidation,
    cli_auth_results::{CliSessionSummary, NewCliSession},
    entities,
    integer_columns::{i64_to_u64, optional_i64_to_u64, u64_to_i64},
};
use crate::error::PostgresError;
use scope_domain::account::{
    SessionIdentity,
    cli_auth::{CliSessionState, PresentedCliSessionToken, ProposedCliSessionTokenUse},
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseTransaction,
    EntityTrait, IntoActiveModel, QueryFilter, Statement, sea_query::Expr,
};

pub(super) async fn insert_cli_session_in_tx<C>(
    conn: &C,
    user_id: &str,
    session: NewCliSession,
) -> Result<SessionIdentity, PostgresError>
where
    C: sea_orm::ConnectionTrait,
{
    let created_at_unix = u64_to_i64(session.created_at_unix, "CLI session creation time")?;
    entities::cli_session::Model {
        id: session.id,
        token_hash: session.token_hash,
        user_id: user_id.to_string(),
        label: session.label,
        created_at_unix,
        last_used_at_unix: None,
        expires_at_unix: u64_to_i64(session.expires_at_unix, "CLI session expiry")?,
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
    if let Some(session) = entities::cli_session::Entity::find()
        .filter(entities::cli_session::Column::TokenHash.eq(token_hash))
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
    let Some(session) = entities::cli_session::Entity::find_by_id(retired.session_id)
        .one(conn)
        .await?
    else {
        return Ok(None);
    };
    Ok(Some((
        session,
        PresentedCliSessionToken::Retired {
            retired_at_unix: i64_to_u64(retired.retired_at_unix, "CLI token retirement time")?,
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
        expires_at_unix: i64_to_u64(session.expires_at_unix, "CLI session expiry")?,
        revoked: session.revoked_at_unix.is_some(),
        user_id: session.user_id.clone(),
        token_issued_at_unix: i64_to_u64(session.token_issued_at_unix, "CLI token issue time")?,
    })
}

pub(super) async fn rotate_cli_session_token(
    tx: &DatabaseTransaction,
    session: entities::cli_session::Model,
    new_token_hash: String,
    expires_at_unix: u64,
    now_unix: u64,
) -> Result<(), PostgresError> {
    let now = u64_to_i64(now_unix, "current time")?;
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
    entities::cli_session::Entity::update_many()
        .filter(entities::cli_session::Column::Id.eq(session.id))
        .col_expr(
            entities::cli_session::Column::TokenHash,
            Expr::value(new_token_hash),
        )
        .col_expr(
            entities::cli_session::Column::TokenIssuedAtUnix,
            Expr::value(now),
        )
        .col_expr(
            entities::cli_session::Column::ExpiresAtUnix,
            Expr::value(u64_to_i64(expires_at_unix, "CLI session expiry")?),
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
    entities::cli_session::Entity::update_many()
        .filter(entities::cli_session::Column::Id.eq(session_id))
        .filter(entities::cli_session::Column::RevokedAtUnix.is_null())
        .col_expr(
            entities::cli_session::Column::RevokedAtUnix,
            Expr::value(u64_to_i64(now_unix, "current time")?),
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
        created_at_unix: i64_to_u64(session.created_at_unix, "CLI session creation time")?,
        last_used_at_unix: optional_i64_to_u64(
            session.last_used_at_unix,
            "CLI session last use time",
        )?,
        expires_at_unix: i64_to_u64(session.expires_at_unix, "CLI session expiry")?,
    })
}

const CLI_SESSION_ACTIVITY_INTERVAL_SECONDS: u64 = 60;

pub(super) fn cli_session_use_is_stale(
    last_used_at_unix: Option<i64>,
    now_unix: u64,
) -> Result<bool, PostgresError> {
    let threshold = u64_to_i64(
        now_unix.saturating_sub(CLI_SESSION_ACTIVITY_INTERVAL_SECONDS),
        "CLI session activity threshold",
    )?;
    Ok(last_used_at_unix.is_none_or(|last_used| last_used <= threshold))
}

pub(super) async fn record_cli_session_use<C: ConnectionTrait>(
    conn: &C,
    session_id: &str,
    now_unix: u64,
) -> Result<(), PostgresError> {
    conn.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE scope_cli_sessions SET last_used_at_unix = $2
         WHERE id = $1 AND revoked_at_unix IS NULL AND expires_at_unix > $2
           AND (last_used_at_unix IS NULL OR last_used_at_unix <= $3)",
        [
            session_id.into(),
            u64_to_i64(now_unix, "CLI session activity time")?.into(),
            u64_to_i64(
                now_unix.saturating_sub(CLI_SESSION_ACTIVITY_INTERVAL_SECONDS),
                "CLI session activity threshold",
            )?
            .into(),
        ],
    ))
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::fixtures::{store_with_repositories, user};
    use sea_orm::EntityTrait;

    #[tokio::test]
    async fn successful_session_authentication_records_throttled_monotonic_activity() {
        let store = store_with_repositories([]);
        let user = user("user_session_activity", "session-activity");
        store
            .auth()
            .insert_user_for_tests(user.clone())
            .await
            .unwrap();
        insert_cli_session_in_tx(
            store.db.as_ref(),
            &user.id,
            NewCliSession {
                id: "session_activity".into(),
                token_hash: "activity-token-hash".into(),
                label: "Activity test".into(),
                created_at_unix: 100,
                expires_at_unix: 1000,
            },
        )
        .await
        .unwrap();
        let auth = store.auth();
        for (now, expected) in [(110, 110), (120, 110), (170, 170), (160, 170)] {
            auth.verify_cli_session_by_hash("activity-token-hash", now)
                .await
                .unwrap();
            let session = entities::cli_session::Entity::find_by_id("session_activity")
                .one(store.db.as_ref())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(session.last_used_at_unix, Some(expected));
        }
        assert!(
            auth.verify_cli_session_by_hash("activity-token-hash", 1000)
                .await
                .is_err()
        );
        auth.revoke_cli_session_by_hash("activity-token-hash", 180)
            .await
            .unwrap();
        assert!(
            auth.verify_cli_session_by_hash("activity-token-hash", 190)
                .await
                .is_err()
        );
        let session = entities::cli_session::Entity::find_by_id("session_activity")
            .one(store.db.as_ref())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(session.last_used_at_unix, Some(170));
    }
}
