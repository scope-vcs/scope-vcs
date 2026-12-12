use crate::db::{integer_columns::IntColExt, sql::PgConnExt, sql::RowExt};
use crate::{db::RequestStore, error::PostgresError};
use scope_domain::requests::github_recheck_at;
use sea_orm::TransactionTrait;

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "defer_github_branch_deletion"))]
    pub async fn defer_github_branch_deletion(
        &self,
        id: &str,
        claim_token: &str,
        reason: &str,
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        let tx = self.db.begin().await?;
        let Some(claimed) = tx
            .pg_one(
                "SELECT created_at_unix FROM scope_github_pushes
                  WHERE id = $1 AND claim_token = $2 AND state = 'running' AND kind = 'delete'
                    FOR UPDATE",
                [id.into(), claim_token.into()],
            )
            .await?
        else {
            return Ok(());
        };
        let queued_at_unix = claimed.u64("created_at_unix", "GitHub push queue time")?;
        let recheck_at_unix = github_recheck_at(queued_at_unix, now_unix);
        tx.pg_exec(
            "UPDATE scope_github_pushes
                SET state = 'queued', lease_until_unix = NULL, claim_token = NULL,
                    attempts = attempts - 1, next_attempt_at_unix = $2, last_error = $3,
                    updated_at_unix = greatest($4, updated_at_unix)
              WHERE id = $1",
            [
                id.into(),
                recheck_at_unix.to_i64("GitHub push recheck time")?.into(),
                reason.into(),
                now_unix.to_i64("GitHub push time")?.into(),
            ],
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
}
