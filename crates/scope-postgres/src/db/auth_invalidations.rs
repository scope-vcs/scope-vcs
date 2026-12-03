use super::{AuthStore, repo_change_notifications::resubscribe};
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
        let database_url = self.postgres_database_url.clone().ok_or_else(|| {
            PostgresError::internal_message("auth invalidation listener requires a PostgreSQL URL")
        })?;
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

#[cfg(test)]
mod tests {
    use super::{AuthInvalidation, AuthInvalidationFeed};
    use crate::db::{
        MetadataStore, NewCliSession, cli_sessions::insert_cli_session_in_tx,
        test_support::fixtures::store_with_repositories,
    };
    use scope_domain::account::{ExternalIdentity, cli_auth::CLI_SESSION_RETIRED_TOKEN_GRACE_SECS};
    use sea_orm::ConnectionTrait as _;
    use std::time::Duration;
    use tokio::sync::mpsc;

    const MARK: &str = "auth_invalidation_feed_";

    async fn next(
        feed: &mut mpsc::UnboundedReceiver<AuthInvalidationFeed>,
        user_id: &str,
    ) -> AuthInvalidationFeed {
        loop {
            let event = tokio::time::timeout(Duration::from_secs(4), feed.recv())
                .await
                .unwrap()
                .unwrap();
            let ours = match &event {
                AuthInvalidationFeed::Invalidated(AuthInvalidation::User {
                    user_id: id, ..
                }) => id == user_id,
                AuthInvalidationFeed::Invalidated(AuthInvalidation::CliToken { token_hash }) => {
                    token_hash.starts_with(MARK)
                }
                AuthInvalidationFeed::Invalidated(AuthInvalidation::CliSession { session_id }) => {
                    session_id.starts_with(MARK)
                }
                AuthInvalidationFeed::Subscribed
                | AuthInvalidationFeed::Unsubscribed
                | AuthInvalidationFeed::Unreadable => true,
            };
            if ours {
                return event;
            }
        }
    }

    async fn session(store: &MetadataStore, user_id: &str, name: &str) -> String {
        let token_hash = format!("{MARK}{name}_token");
        insert_cli_session_in_tx(
            store.db.as_ref(),
            user_id,
            NewCliSession {
                id: format!("{MARK}{name}"),
                token_hash: token_hash.clone(),
                label: "Auth invalidation test".into(),
                created_at_unix: 100,
                expires_at_unix: 10_000,
            },
        )
        .await
        .unwrap();
        token_hash
    }

    fn cli_session(name: &str) -> AuthInvalidationFeed {
        AuthInvalidationFeed::Invalidated(AuthInvalidation::CliSession {
            session_id: format!("{MARK}{name}"),
        })
    }

    #[tokio::test]
    async fn committed_auth_changes_reach_listeners_and_lost_connections_are_announced() {
        let store = store_with_repositories([]);
        let auth = store.auth();
        let (sent, mut feed) = mpsc::unbounded_channel();
        let follower = auth.clone();
        let listener = tokio::spawn(async move {
            follower
                .follow_auth_invalidations(move |event| sent.send(event).unwrap())
                .await
        });
        assert_eq!(next(&mut feed, "").await, AuthInvalidationFeed::Subscribed);

        let user = auth
            .resolve_clerk_user(&ExternalIdentity {
                provider: "clerk".into(),
                subject: format!("{MARK}subject"),
                email: Some("Auth.Invalidation@Example.com".into()),
                email_verified: true,
            })
            .await
            .unwrap()
            .user;
        let user_invalidation = AuthInvalidationFeed::Invalidated(AuthInvalidation::User {
            user_id: user.id.clone(),
            emails: vec!["auth.invalidation@example.com".into()],
        });
        assert_eq!(next(&mut feed, &user.id).await, user_invalidation);

        let rotated = session(&store, &user.id, "rotated").await;
        auth.rotate_cli_session_by_hash(&rotated, format!("{MARK}rotated_next"), 110)
            .await
            .unwrap();
        assert_eq!(
            next(&mut feed, &user.id).await,
            AuthInvalidationFeed::Invalidated(AuthInvalidation::CliToken {
                token_hash: rotated.clone(),
            })
        );
        let reused_at = 111 + CLI_SESSION_RETIRED_TOKEN_GRACE_SECS;
        assert!(
            auth.verify_cli_session_by_hash(&rotated, reused_at)
                .await
                .is_err()
        );
        assert_eq!(next(&mut feed, &user.id).await, cli_session("rotated"));

        let logged_out = session(&store, &user.id, "logged_out").await;
        auth.revoke_cli_session_by_hash(&logged_out, 400)
            .await
            .unwrap();
        assert_eq!(next(&mut feed, &user.id).await, cli_session("logged_out"));

        session(&store, &user.id, "revoked").await;
        assert!(
            auth.revoke_cli_session_for_user(&user, &format!("{MARK}missing"), 400)
                .await
                .is_err()
        );
        auth.revoke_cli_session_for_user(&user, &format!("{MARK}revoked"), 400)
            .await
            .unwrap();
        assert_eq!(next(&mut feed, &user.id).await, cli_session("revoked"));

        auth.delete_account(&user.id, 500).await.unwrap();
        assert_eq!(next(&mut feed, &user.id).await, user_invalidation);

        store
            .db
            .execute_unprepared("SELECT pg_notify('scope_auth_invalidations', 'unreadable')")
            .await
            .unwrap();
        assert_eq!(
            next(&mut feed, &user.id).await,
            AuthInvalidationFeed::Unreadable
        );

        store
            .db
            .execute_unprepared(
                "SELECT pg_terminate_backend(pid) FROM pg_stat_activity
                 WHERE datname = current_database()
                   AND query LIKE 'LISTEN \"scope_auth_invalidations\"%'",
            )
            .await
            .unwrap();
        assert_eq!(
            next(&mut feed, &user.id).await,
            AuthInvalidationFeed::Unsubscribed
        );
        assert_eq!(
            next(&mut feed, &user.id).await,
            AuthInvalidationFeed::Subscribed
        );
        listener.abort();
    }
}
