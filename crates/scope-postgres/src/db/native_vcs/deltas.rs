use super::rows::{self, change_id, seq, seq_column};
use crate::db::statement;
use crate::{
    db::{NativeCheckoutSnapshot, NativeVcsStore, begin_metadata_read_snapshot, json::decode_json},
    error::PostgresError,
};
use scope_domain::views::ZoneId;
use scope_vcs::ZoneDelta;
use sea_orm::{ConnectionTrait, DatabaseTransaction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeDeltaPageLimit {
    pub max_deltas: usize,
    pub max_ops: usize,
    pub max_bytes: usize,
    pub allow_first_oversized: bool,
}

impl Default for NativeDeltaPageLimit {
    fn default() -> Self {
        Self {
            max_deltas: usize::MAX,
            max_ops: usize::MAX,
            max_bytes: usize::MAX,
            allow_first_oversized: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeDeltaPage {
    pub history_floor_seq: u64,
    pub deltas: Vec<ZoneDelta>,
    pub sources: Vec<NativeDeltaSource>,
    pub ops: usize,
    pub bytes: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeDeltaSource {
    pub has_other_zones: bool,
    pub sibling_zones: Vec<ZoneId>,
}

fn sql_limit(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_deltas_after"))]
    pub async fn zone_deltas_after(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        after_seq: u64,
        through_seq: u64,
        limit: NativeDeltaPageLimit,
    ) -> Result<NativeDeltaPage, PostgresError> {
        if after_seq >= through_seq || limit.max_deltas == 0 {
            return Ok(NativeDeltaPage::default());
        }
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let history_floor_seq = tx
            .query_one_raw(statement(
                "SELECT history_floor_seq FROM scope_vcs_zone_frontiers
                 WHERE repo_id = $1 AND zone_id = $2",
                vec![repo_id.into(), zone.as_str().into()],
            ))
            .await?
            .map_or(Ok(0), |row| seq(row.try_get("", "history_floor_seq")?))?;
        let page = read_deltas(
            &tx,
            repo_id,
            zone,
            after_seq,
            through_seq,
            limit,
            history_floor_seq,
        )
        .await?;
        tx.commit().await?;
        Ok(page)
    }
}

impl NativeCheckoutSnapshot {
    pub async fn history_was_pruned(&self, zone: &ZoneId) -> Result<bool, PostgresError> {
        let Some(head) = self
            .heads
            .get(zone)
            .filter(|head| head.history_floor_seq > 0)
        else {
            return Ok(false);
        };
        let row = self
            .tx
            .query_one_raw(statement(
                "SELECT NOT EXISTS (
                 SELECT 1 FROM scope_vcs_delta_log
                 WHERE repo_id = $1 AND zone_id = $2 AND zone_seq = $3
             ) AND EXISTS (
                 SELECT 1 FROM scope_vcs_delta_log
                 WHERE repo_id = $1 AND zone_id = $2 AND zone_seq = $3 + 1 AND parent_seq = $3
             ) AS pruned",
                vec![
                    self.repo_id.as_str().into(),
                    zone.as_str().into(),
                    seq_column(head.history_floor_seq)?.into(),
                ],
            ))
            .await?
            .ok_or_else(|| PostgresError::internal_message("missing history boundary"))?;
        Ok(row.try_get("", "pruned")?)
    }

    pub async fn deltas_after(
        &self,
        zone: &ZoneId,
        after_seq: u64,
        limit: NativeDeltaPageLimit,
    ) -> Result<NativeDeltaPage, PostgresError> {
        let head = self
            .heads
            .get(zone)
            .ok_or_else(|| PostgresError::not_found("zone not found"))?;
        read_deltas(
            &self.tx,
            &self.repo_id,
            zone,
            after_seq,
            head.head_seq,
            limit,
            head.history_floor_seq,
        )
        .await
    }
}

async fn read_deltas(
    tx: &DatabaseTransaction,
    repo_id: &str,
    zone: &ZoneId,
    after_seq: u64,
    through_seq: u64,
    limit: NativeDeltaPageLimit,
    history_floor_seq: u64,
) -> Result<NativeDeltaPage, PostgresError> {
    let rows = tx
            .query_all_raw(statement(
                "WITH candidate AS (
                   SELECT zone_seq, change_id, parent_seq, author_id, message, occurred_at_unix,
                          ops_json, has_other_zones, ARRAY(
                            SELECT other.zone_id FROM scope_vcs_history other
                            WHERE other.repo_id = log.repo_id AND other.repo_seq = log.repo_seq
                              AND other.change_id = log.change_id AND other.zone_id <> log.zone_id
                              AND jsonb_array_length(other.ops_json) > 0
                          ) AS sibling_zones,
                          jsonb_array_length(ops_json)::BIGINT AS op_count,
                          (octet_length(ops_json::text) + octet_length(message) + 256)::BIGINT AS row_bytes
                   FROM scope_vcs_history log
                   WHERE repo_id = $1 AND zone_id = $2 AND zone_seq > $3
                     AND zone_seq <= $4
                   ORDER BY zone_seq
                   LIMIT $5
                 ),
                 windowed AS (
                   SELECT zone_seq, change_id, parent_seq, author_id, message, occurred_at_unix,
                          ops_json, has_other_zones, sibling_zones, op_count, row_bytes,
                          ROW_NUMBER() OVER (ORDER BY zone_seq) AS row_num,
                          SUM(op_count) OVER (ORDER BY zone_seq) AS cum_ops,
                          SUM(row_bytes) OVER (ORDER BY zone_seq) AS cum_bytes
                   FROM candidate
                 )
                 SELECT zone_seq, change_id, parent_seq, author_id, message, occurred_at_unix,
                        ops_json, has_other_zones, sibling_zones, op_count, row_bytes
                 FROM windowed
                 WHERE (row_num = 1 AND $8) OR (cum_ops <= $6 AND cum_bytes <= $7)
                 ORDER BY zone_seq",
                vec![
                    repo_id.into(),
                    zone.as_str().into(),
                    seq_column(after_seq)?.into(),
                    seq_column(through_seq)?.into(),
                    sql_limit(limit.max_deltas).into(),
                    sql_limit(limit.max_ops).into(),
                    sql_limit(limit.max_bytes).into(),
                    limit.allow_first_oversized.into(),
                ],
            ))
            .await?;
    let mut page = NativeDeltaPage {
        history_floor_seq,
        deltas: Vec::with_capacity(rows.len()),
        sources: Vec::with_capacity(rows.len()),
        ops: 0,
        bytes: 0,
    };
    for row in rows {
        let op_count =
            usize::try_from(row.try_get::<i64>("", "op_count")?.max(0)).unwrap_or(usize::MAX);
        let row_bytes =
            usize::try_from(row.try_get::<i64>("", "row_bytes")?.max(0)).unwrap_or(usize::MAX);
        page.ops = page.ops.saturating_add(op_count);
        page.bytes = page.bytes.saturating_add(row_bytes);
        page.sources.push(NativeDeltaSource {
            has_other_zones: row.try_get("", "has_other_zones")?,
            sibling_zones: row
                .try_get::<Vec<String>>("", "sibling_zones")?
                .into_iter()
                .map(rows::zone)
                .collect::<Result<_, _>>()?,
        });
        page.deltas.push(ZoneDelta {
            zone_seq: seq(row.try_get("", "zone_seq")?)?,
            change_id: change_id(&row.try_get::<String>("", "change_id")?)?,
            parent_seq: seq(row.try_get("", "parent_seq")?)?,
            author_id: row.try_get("", "author_id")?,
            message: row.try_get("", "message")?,
            occurred_at_unix: row.try_get("", "occurred_at_unix")?,
            ops: decode_json(row.try_get("", "ops_json")?)?,
        });
    }
    Ok(page)
}
