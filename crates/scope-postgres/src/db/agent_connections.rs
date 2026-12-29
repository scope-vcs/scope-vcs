use super::{
    AuthInvalidation, AuthStore,
    auth_invalidations::notify_auth_invalidation,
    entities,
    sql::{IntColExt, PgConnExt, RowExt, prefixed_columns},
};
use crate::error::PostgresError;
use scope_domain::account::{UserAccount, deletion::CLERK_PROVIDER};
use sea_orm::{FromQueryResult, TransactionTrait};

const AGENT_ACTIVITY_INTERVAL_SECONDS: u64 = 60;

pub struct AgentUser {
    pub user: UserAccount,
    pub revoked: bool,
    pub use_unrecorded: bool,
}

pub struct AgentConnection {
    pub client_id: String,
    pub name: Option<String>,
    pub last_used_at_unix: u64,
    pub revoked: bool,
}

impl AuthStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "agent_user"))]
    pub async fn agent_user(
        &self,
        subject: &str,
        client_id: &str,
        now_unix: u64,
    ) -> Result<Option<AgentUser>, PostgresError> {
        let recorded_since = now_unix
            .saturating_sub(AGENT_ACTIVITY_INTERVAL_SECONDS)
            .to_i64("agent activity threshold")?;
        self.db
            .pg_one(
                format!(
                    "SELECT {}, agent.revoked_at_unix IS NOT NULL AS revoked,
                         COALESCE(agent.last_used_at_unix <= $4, TRUE) AS use_unrecorded
                     FROM scope_auth_identities identity
                     JOIN scope_users account ON account.id = identity.user_id
                     LEFT JOIN scope_agent_connections agent
                         ON agent.user_id = account.id AND agent.client_id = $3
                     WHERE identity.provider = $1 AND identity.subject = $2",
                    prefixed_columns::<entities::user::Column>("account", "u_"),
                ),
                [
                    CLERK_PROVIDER.into(),
                    subject.into(),
                    client_id.into(),
                    recorded_since.into(),
                ],
            )
            .await?
            .map(|row| {
                Ok(AgentUser {
                    user: entities::user::Model::from_query_result(&row, "u_")?.into_domain(),
                    revoked: row.col("revoked")?,
                    use_unrecorded: row.col("use_unrecorded")?,
                })
            })
            .transpose()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "record_agent_use"))]
    pub async fn record_agent_use(
        &self,
        user_id: &str,
        client_id: &str,
        now_unix: u64,
    ) -> Result<bool, PostgresError> {
        Ok(self
            .db
            .pg_scalar::<bool>(
                "INSERT INTO scope_agent_connections (user_id, client_id, last_used_at_unix)
                 VALUES ($1, $2, $3)
                 ON CONFLICT (user_id, client_id) DO UPDATE
                 SET last_used_at_unix = GREATEST(
                     scope_agent_connections.last_used_at_unix, EXCLUDED.last_used_at_unix)
                 WHERE scope_agent_connections.revoked_at_unix IS NULL
                 RETURNING name IS NULL",
                [
                    user_id.into(),
                    client_id.into(),
                    now_unix.to_i64("agent activity time")?.into(),
                ],
            )
            .await?
            .unwrap_or(false))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "name_agent"))]
    pub async fn name_agent(
        &self,
        user_id: &str,
        client_id: &str,
        name: &str,
    ) -> Result<(), PostgresError> {
        self.db
            .pg_run(
                "UPDATE scope_agent_connections SET name = $3
                 WHERE user_id = $1 AND client_id = $2",
                [user_id.into(), client_id.into(), name.into()],
            )
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "agent_connections"))]
    pub async fn agent_connections(
        &self,
        user_id: &str,
    ) -> Result<Vec<AgentConnection>, PostgresError> {
        self.db
            .pg_all(
                "SELECT client_id, name, last_used_at_unix, revoked_at_unix IS NOT NULL AS revoked
                 FROM scope_agent_connections WHERE user_id = $1
                 ORDER BY revoked, last_used_at_unix DESC, client_id",
                [user_id.into()],
            )
            .await?
            .into_iter()
            .map(|row| {
                Ok(AgentConnection {
                    client_id: row.col("client_id")?,
                    name: row.col("name")?,
                    last_used_at_unix: row.u64("last_used_at_unix", "agent last use time")?,
                    revoked: row.col("revoked")?,
                })
            })
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "set_agent_revocation"))]
    pub async fn set_agent_revocation(
        &self,
        user_id: &str,
        client_id: &str,
        revoked_at_unix: Option<u64>,
    ) -> Result<(), PostgresError> {
        let tx = self.db.begin().await?;
        let changed = tx
            .pg_exec(
                "UPDATE scope_agent_connections SET revoked_at_unix = $3
                 WHERE user_id = $1 AND client_id = $2",
                [
                    user_id.into(),
                    client_id.into(),
                    revoked_at_unix.to_i64("agent revocation time")?.into(),
                ],
            )
            .await?;
        if changed.rows_affected() == 0 {
            return Err(PostgresError::not_found("connected agent not found"));
        }
        notify_auth_invalidation(
            &tx,
            &AuthInvalidation::User {
                user_id: user_id.to_string(),
                emails: Vec::new(),
            },
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
}
