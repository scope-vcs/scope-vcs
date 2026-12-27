use super::super::{RepositoryStore, github::read_queue::GitHubReadQueue};
use crate::db::{sql::IntColExt, sql::PgConnExt};
use crate::error::PostgresError;
use scope_domain::github::webhook_delivery::GitHubWebhookDeliveryFinish;
use sea_orm::FromQueryResult;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubWebhookDelivery {
    pub delivery_id: String,
    pub event: String,
    pub payload: Vec<u8>,
    pub attempts: u32,
}

#[derive(FromQueryResult)]
struct DeliveryRow {
    delivery_id: String,
    event: String,
    payload: Vec<u8>,
    attempts: i32,
}

const DELIVERIES: GitHubReadQueue = GitHubReadQueue {
    table: "scope_github_webhook_deliveries",
    key: &["delivery_id"],
    joined: "",
    joined_on: "",
    returning: "read.delivery_id, read.event, read.payload, read.attempts",
    label: "GitHub webhook delivery",
};

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "queue_github_webhook_delivery"))]
    pub async fn queue_github_webhook_delivery(
        &self,
        delivery_id: &str,
        event: &str,
        payload: &[u8],
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        let now = now_unix.to_i64("GitHub webhook delivery time")?;
        self.db
            .pg_run(
                "INSERT INTO scope_github_webhook_deliveries
                    (delivery_id, event, payload, attempts, next_attempt_at_unix, received_at_unix)
                 VALUES ($1, $2, $3, 0, $4, $4)
                 ON CONFLICT (delivery_id) DO NOTHING",
                [
                    delivery_id.into(),
                    event.into(),
                    payload.to_vec().into(),
                    now.into(),
                ],
            )
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "claim_due_github_webhook_deliveries"))]
    pub async fn claim_due_github_webhook_deliveries(
        &self,
        now_unix: u64,
        lease_until_unix: u64,
        limit: u64,
    ) -> Result<Vec<GitHubWebhookDelivery>, PostgresError> {
        DELIVERIES
            .claim_due::<DeliveryRow>(self.db.as_ref(), now_unix, lease_until_unix, limit)
            .await?
            .into_iter()
            .map(|row| {
                Ok(GitHubWebhookDelivery {
                    delivery_id: row.delivery_id,
                    event: row.event,
                    payload: row.payload,
                    attempts: row.attempts.to_u32("GitHub webhook delivery attempts")?,
                })
            })
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "finish_github_webhook_delivery"))]
    pub async fn finish_github_webhook_delivery(
        &self,
        delivery: &GitHubWebhookDelivery,
        finish: GitHubWebhookDeliveryFinish,
    ) -> Result<(), PostgresError> {
        let claim = vec![
            delivery.delivery_id.clone().into(),
            delivery
                .attempts
                .to_i32("GitHub webhook delivery attempts")?
                .into(),
        ];
        match finish {
            GitHubWebhookDeliveryFinish::Done | GitHubWebhookDeliveryFinish::GaveUp => {
                DELIVERIES
                    .finish(self.db.as_ref(), &["attempts"], claim, None)
                    .await
            }
            GitHubWebhookDeliveryFinish::RetryAt(retry_at_unix) => {
                DELIVERIES
                    .finish(self.db.as_ref(), &["attempts"], claim, Some(retry_at_unix))
                    .await
            }
            GitHubWebhookDeliveryFinish::RetryUncountedAt(retry_at_unix) => {
                let mut values = claim;
                values.push(retry_at_unix.to_i64("GitHub webhook delivery time")?.into());
                self.db
                    .pg_run(
                        "UPDATE scope_github_webhook_deliveries
                            SET attempts = attempts - 1, next_attempt_at_unix = $3
                          WHERE delivery_id = $1 AND attempts = $2",
                        values,
                    )
                    .await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::db::{MetadataStore, TestDatabaseTarget, sql::PgConnExt};

    #[tokio::test]
    async fn a_claim_takes_no_more_deliveries_than_asked() {
        let target = TestDatabaseTarget::required().unwrap();
        let store = MetadataStore::connect_fresh_for_tests(&target).unwrap();
        let repositories = store.repositories();
        for (received_at, id) in ["first", "second", "third"].into_iter().enumerate() {
            repositories
                .queue_github_webhook_delivery(id, "push", b"{}", received_at as u64)
                .await
                .unwrap();
            if id == "first" {
                let statistics = "ANALYZE scope_github_webhook_deliveries";
                store.db.pg_run(statistics, []).await.unwrap();
            }
        }

        for expected in ["first", "second", "third"] {
            let claimed = repositories
                .claim_due_github_webhook_deliveries(10, 100, 1)
                .await
                .unwrap();
            let ids = claimed.into_iter().map(|delivery| delivery.delivery_id);
            assert_eq!(ids.collect::<Vec<_>>(), [expected]);
        }
    }
}
