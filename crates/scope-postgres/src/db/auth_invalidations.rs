use super::{AuthStore, connection::session_database_url, repo_change_notifications::resubscribe};
use crate::error::PostgresError;
use sea_orm::{ConnectionTrait, DbBackend, Statement};
use serde::{Deserialize, Serialize};
use std::convert::Infallible;

const POSTGRES_AUTH_INVALIDATION_CHANNEL: &str = "scope_auth_invalidations";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuthInvalidation {
    CliToken {
        token_hash: String,
    },
    CliSession {
        session_id: String,
    },
    User {
        user_id: String,
        emails: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthInvalidationFeed {
    Subscribed,
    Unsubscribed,
    Unreadable,
    Invalidated(AuthInvalidation),
}

impl AuthStore {
    pub async fn follow_auth_invalidations(
        &self,
        apply: impl Fn(AuthInvalidationFeed),
    ) -> Result<Infallible, PostgresError> {
        let database_url = session_database_url(
            self.direct_database_url.as_ref(),
            "auth invalidation listener",
        )?;
        loop {
            let mut listener = resubscribe(&database_url, POSTGRES_AUTH_INVALIDATION_CHANNEL).await;
            listener.eager_reconnect(false);
            apply(AuthInvalidationFeed::Subscribed);
            loop {
                match listener.try_recv().await {
                    Ok(Some(notification)) => apply(
                        serde_json::from_str(notification.payload())
                            .map_or(AuthInvalidationFeed::Unreadable, |invalidation| {
                                AuthInvalidationFeed::Invalidated(invalidation)
                            }),
                    ),
                    Ok(None) => {
                        tracing::warn!("auth invalidation listener lost its connection");
                        break;
                    }
                    Err(error) => {
                        tracing::warn!(%error, "auth invalidation listener disconnected");
                        break;
                    }
                }
            }
            apply(AuthInvalidationFeed::Unsubscribed);
        }
    }
}

pub(super) async fn notify_auth_invalidation<C: ConnectionTrait>(
    conn: &C,
    invalidation: &AuthInvalidation,
) -> Result<(), PostgresError> {
    let payload = serde_json::to_string(invalidation).map_err(PostgresError::internal)?;
    conn.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT pg_notify($1, $2)",
        [POSTGRES_AUTH_INVALIDATION_CHANNEL.into(), payload.into()],
    ))
    .await?;
    Ok(())
}
