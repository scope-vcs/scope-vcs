use crate::{
    db::{
        NativeVcsStore,
        json::{decode_json, encode_json},
    },
    error::PostgresError,
};
use scope_domain::views::{ViewId, ZoneId};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeUploadTicket {
    pub ticket_id: String,
    pub repo_id: String,
    pub view: ViewId,
    pub author_id: String,
    pub incarnation_id: String,
    pub policy_digest: String,
    pub expected_zone_seqs: BTreeMap<ZoneId, u64>,
    pub expires_at_unix: i64,
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_insert_ticket"))]
    pub async fn insert_upload_ticket(
        &self,
        ticket: &NativeUploadTicket,
        now_unix: i64,
    ) -> Result<(), PostgresError> {
        self.db
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "DELETE FROM scope_vcs_upload_tickets WHERE expires_at_unix < $1",
                [now_unix.into()],
            ))
            .await?;
        self.db
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "INSERT INTO scope_vcs_upload_tickets (
                    ticket_id, repo_id, view_id, author_id, incarnation_id, policy_digest,
                    expected_zone_seqs_json, expires_at_unix
                 ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
                [
                    ticket.ticket_id.as_str().into(),
                    ticket.repo_id.as_str().into(),
                    ticket.view.as_str().into(),
                    ticket.author_id.as_str().into(),
                    ticket.incarnation_id.as_str().into(),
                    ticket.policy_digest.as_str().into(),
                    encode_json(&ticket.expected_zone_seqs)?.into(),
                    ticket.expires_at_unix.into(),
                ],
            ))
            .await?;
        Ok(())
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_ticket"))]
    pub async fn upload_ticket(
        &self,
        ticket_id: &str,
    ) -> Result<Option<NativeUploadTicket>, PostgresError> {
        let Some(row) = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT ticket_id, repo_id, view_id, author_id, incarnation_id, policy_digest,
                        expected_zone_seqs_json, expires_at_unix
                 FROM scope_vcs_upload_tickets WHERE ticket_id = $1",
                [ticket_id.into()],
            ))
            .await?
        else {
            return Ok(None);
        };
        Ok(Some(NativeUploadTicket {
            ticket_id: row.try_get("", "ticket_id")?,
            repo_id: row.try_get("", "repo_id")?,
            view: ViewId::parse(&row.try_get::<String>("", "view_id")?)?,
            author_id: row.try_get("", "author_id")?,
            incarnation_id: row.try_get("", "incarnation_id")?,
            policy_digest: row.try_get("", "policy_digest")?,
            expected_zone_seqs: decode_json(row.try_get("", "expected_zone_seqs_json")?)?,
            expires_at_unix: row.try_get("", "expires_at_unix")?,
        }))
    }
}
