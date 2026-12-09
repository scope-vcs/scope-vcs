use super::integer_columns::usize_to_i64;
use crate::error::PostgresError;
use scope_domain::{history::HistoryEntry, views::ViewId};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use sha2::{Digest, Sha256};

pub(super) async fn append_history_entries<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    view: &ViewId,
    first_position: usize,
    entries: &[HistoryEntry],
) -> Result<(), PostgresError> {
    for (batch_index, batch) in entries.chunks(500).enumerate() {
        let mut payload_values = Vec::with_capacity(batch.len() * 3);
        let mut entry_values = Vec::with_capacity(batch.len() * 5);
        let mut payload_rows = Vec::with_capacity(batch.len());
        let mut entry_rows = Vec::with_capacity(batch.len());
        for (index, entry) in batch.iter().enumerate() {
            let payload = serde_json::to_value(entry).map_err(PostgresError::internal)?;
            let payload_hash = hex::encode(Sha256::digest(
                serde_json::to_vec(&payload).map_err(PostgresError::internal)?,
            ));
            let position = usize_to_i64(
                first_position + batch_index * 500 + index,
                "history position",
            )?;
            let offset = index * 3;
            payload_values.extend([repo_id.into(), payload_hash.clone().into(), payload.into()]);
            payload_rows.push(format!("(${},${},${})", offset + 1, offset + 2, offset + 3));
            let offset = index * 5;
            entry_values.extend([
                repo_id.into(),
                view.as_str().into(),
                position.into(),
                entry.source_id.clone().into(),
                payload_hash.into(),
            ]);
            entry_rows.push(format!(
                "(${},${},${},${},${})",
                offset + 1,
                offset + 2,
                offset + 3,
                offset + 4,
                offset + 5
            ));
        }
        conn.execute_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
            format!("INSERT INTO scope_repository_history_payloads (repo_id,payload_hash,payload) VALUES {} ON CONFLICT DO NOTHING", payload_rows.join(",")), payload_values,
        )).await?;
        conn.execute_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
            format!("INSERT INTO scope_repository_history_entries (repo_id,audience,position,source_id,payload_hash) VALUES {}", entry_rows.join(",")), entry_values,
        )).await?;
    }
    Ok(())
}

pub(super) async fn delete_history_payloads<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<(), PostgresError> {
    conn.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "DELETE FROM scope_repository_history_payloads WHERE repo_id=$1",
        [repo_id.into()],
    ))
    .await?;
    Ok(())
}
