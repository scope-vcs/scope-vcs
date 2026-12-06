use super::rows::{DRAFT, PUBLISHED, mode_text, seq, seq_column};
use crate::{
    db::{NativeVcsStore, integer_columns::u64_to_i64, json::encode_json},
    error::PostgresError,
};
use scope_domain::views::ZoneId;
use scope_vcs::{ChangeId, DeltaOp, HashDomain, ObjectId, ZoneDelta, ZoneEntry, ZoneManifest};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseTransaction, Statement, TransactionTrait, Value,
};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeZoneCommit {
    pub zone: ZoneId,
    pub expected_head: u64,
    pub ops: Vec<DeltaOp>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NativeObjectPayload {
    Inline(Vec<u8>),
    Slab(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeObjectWrite {
    pub zone: ZoneId,
    pub object_id: ObjectId,
    pub size_bytes: u64,
    pub payload: NativeObjectPayload,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeSlabWrite {
    pub zone: ZoneId,
    pub slab_id: String,
    pub object_key: String,
    pub min_seq: u64,
    pub max_seq: u64,
    pub compressed_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeCommit {
    pub repo_id: String,
    pub change_id: ChangeId,
    pub parent_change_id: Option<ChangeId>,
    pub author_id: String,
    pub message: String,
    pub occurred_at_unix: i64,
    pub zones: Vec<NativeZoneCommit>,
    pub slabs: Vec<NativeSlabWrite>,
    pub objects: Vec<NativeObjectWrite>,
    pub consume_ticket: Option<String>,
}

fn statement(sql: &str, values: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_commit"))]
    pub async fn commit(
        &self,
        commit: NativeCommit,
    ) -> Result<BTreeMap<ZoneId, u64>, PostgresError> {
        let tx = self.db.begin().await?;
        tx.execute_raw(statement(
            "SELECT pg_advisory_xact_lock(
                hashtextextended(current_schema() || ':native-vcs-commit:' || $1, 0)
             )",
            vec![commit.repo_id.as_str().into()],
        ))
        .await?;
        let mut zones = commit.zones.iter().collect::<Vec<_>>();
        zones.sort_by(|left, right| left.zone.cmp(&right.zone));
        let mut heads = BTreeMap::new();
        for zone in zones {
            let next = commit_zone(&tx, &commit, zone).await?;
            heads.insert(zone.zone.clone(), next);
        }
        reject_path_overlaps(&tx, &commit).await?;
        write_objects(&tx, &commit.repo_id, &commit.slabs, &commit.objects, true).await?;
        if !heads.is_empty() {
            let zone_heads = heads
                .iter()
                .map(|(zone, head)| (zone.as_str().to_string(), *head))
                .collect::<BTreeMap<_, _>>();
            tx.execute_raw(statement(
                "INSERT INTO scope_vcs_changes (
                    repo_id, change_id, parent_change_id, author_id, message,
                    occurred_at_unix, zone_heads_json
                 ) VALUES ($1, $2, $3, $4, $5, $6, $7)",
                vec![
                    commit.repo_id.as_str().into(),
                    commit.change_id.to_hex().into(),
                    commit.parent_change_id.map(|id| id.to_hex()).into(),
                    commit.author_id.as_str().into(),
                    commit.message.as_str().into(),
                    commit.occurred_at_unix.into(),
                    encode_json(&zone_heads)?.into(),
                ],
            ))
            .await?;
            tx.execute_raw(statement(
                "UPDATE scope_repositories
                 SET publication_state = 'Ready',
                     change_version = change_version + 1,
                     content_version = change_version + 1
                 WHERE id = $1 AND publication_state = 'AwaitingFirstPush'",
                vec![commit.repo_id.as_str().into()],
            ))
            .await?;
        }
        if let Some(ticket) = &commit.consume_ticket {
            consume_ticket(&tx, &commit.repo_id, ticket).await?;
        }
        tx.commit().await?;
        Ok(heads)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_store_drafts"))]
    pub async fn store_draft_objects(
        &self,
        repo_id: &str,
        slabs: &[NativeSlabWrite],
        objects: &[NativeObjectWrite],
        consume_ticket_id: Option<&str>,
    ) -> Result<(), PostgresError> {
        let tx = self.db.begin().await?;
        write_objects(&tx, repo_id, slabs, objects, false).await?;
        if let Some(ticket) = consume_ticket_id {
            consume_ticket(&tx, repo_id, ticket).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

async fn consume_ticket(
    tx: &DatabaseTransaction,
    repo_id: &str,
    ticket_id: &str,
) -> Result<(), PostgresError> {
    let deleted = tx
        .execute_raw(statement(
            "DELETE FROM scope_vcs_upload_tickets
             WHERE ticket_id = $1 AND repo_id = $2
               AND expires_at_unix >= EXTRACT(EPOCH FROM clock_timestamp())::BIGINT",
            vec![ticket_id.into(), repo_id.into()],
        ))
        .await?
        .rows_affected();
    if deleted == 1 {
        Ok(())
    } else {
        Err(PostgresError::conflict(
            "upload ticket expired or was already used",
        ))
    }
}

async fn commit_zone(
    tx: &DatabaseTransaction,
    commit: &NativeCommit,
    zone: &NativeZoneCommit,
) -> Result<u64, PostgresError> {
    let repo_id = commit.repo_id.as_str();
    tx.execute_raw(statement(
        "INSERT INTO scope_vcs_zone_frontiers (repo_id, zone_id, head_seq, updated_at_unix)
         VALUES ($1, $2, 0, $3) ON CONFLICT (repo_id, zone_id) DO NOTHING",
        vec![
            repo_id.into(),
            zone.zone.as_str().into(),
            commit.occurred_at_unix.max(0).into(),
        ],
    ))
    .await?;
    let row = tx
        .query_one_raw(statement(
            "SELECT head_seq, manifest_bytes FROM scope_vcs_zone_frontiers
             WHERE repo_id = $1 AND zone_id = $2 FOR UPDATE",
            vec![repo_id.into(), zone.zone.as_str().into()],
        ))
        .await?
        .ok_or_else(|| PostgresError::internal_message("zone frontier disappeared"))?;
    let head = seq(row.try_get("", "head_seq")?)?;
    if head != zone.expected_head {
        return Err(PostgresError::conflict(format!(
            "zone {} moved to sequence {head}; sync and retry",
            zone.zone
        )));
    }
    let manifest = match row.try_get::<Option<Vec<u8>>>("", "manifest_bytes")? {
        Some(bytes) => ZoneManifest::decode_canonical(&bytes).map_err(PostgresError::internal)?,
        None => ZoneManifest::empty(),
    };
    let delta = ZoneDelta {
        zone_seq: head + 1,
        change_id: commit.change_id,
        parent_seq: head,
        author_id: commit.author_id.clone(),
        message: commit.message.clone(),
        occurred_at_unix: commit.occurred_at_unix,
        ops: ZoneDelta::sorted_ops(zone.ops.clone()),
    };
    let next = manifest
        .apply_delta(&delta)
        .map_err(PostgresError::invalid_input)?;
    let encoded = next.encode_canonical();
    let manifest_id = ObjectId::hash(HashDomain::Manifest, &encoded);
    tx.execute_raw(statement(
        "INSERT INTO scope_vcs_delta_log (
            repo_id, zone_id, zone_seq, change_id, parent_seq, author_id, message,
            occurred_at_unix, ops_json
         ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        vec![
            repo_id.into(),
            zone.zone.as_str().into(),
            seq_column(delta.zone_seq)?.into(),
            delta.change_id.to_hex().into(),
            seq_column(delta.parent_seq)?.into(),
            delta.author_id.as_str().into(),
            delta.message.as_str().into(),
            delta.occurred_at_unix.into(),
            encode_json(&delta.ops)?.into(),
        ],
    ))
    .await?;
    record_path_states(tx, repo_id, &zone.zone, &delta, &manifest).await?;
    tx.execute_raw(statement(
        "UPDATE scope_vcs_zone_frontiers
         SET head_seq = $3, manifest_id = $4, manifest_bytes = $5, updated_at_unix = $6
         WHERE repo_id = $1 AND zone_id = $2",
        vec![
            repo_id.into(),
            zone.zone.as_str().into(),
            seq_column(delta.zone_seq)?.into(),
            manifest_id.to_hex().into(),
            encoded.into(),
            commit.occurred_at_unix.max(0).into(),
        ],
    ))
    .await?;
    Ok(delta.zone_seq)
}

fn ancestors(path: &str) -> Vec<String> {
    path.match_indices('/')
        .filter(|(index, _)| *index > 0)
        .map(|(index, _)| path[..index].to_string())
        .collect()
}

async fn reject_path_overlaps(
    tx: &DatabaseTransaction,
    commit: &NativeCommit,
) -> Result<(), PostgresError> {
    let mut upserted = (Vec::<String>::new(), Vec::<String>::new());
    let mut prefixes = (Vec::<String>::new(), Vec::<String>::new());
    for zone in &commit.zones {
        for op in &zone.ops {
            let DeltaOp::Upsert { path, .. } = op else {
                continue;
            };
            upserted.0.push(zone.zone.as_str().to_string());
            upserted.1.push(path.as_str().to_string());
            for candidate in ancestors(path.as_str())
                .into_iter()
                .chain([path.as_str().to_string()])
            {
                prefixes.0.push(zone.zone.as_str().to_string());
                prefixes.1.push(candidate);
            }
        }
    }
    if upserted.1.is_empty() {
        return Ok(());
    }
    let overlap = tx
        .query_one_raw(statement(
            "SELECT 1 AS overlap FROM scope_vcs_path_last_seq existing
             WHERE existing.repo_id = $1 AND NOT existing.deleted
               AND (
                 EXISTS (
                   SELECT 1 FROM unnest($4::text[], $5::text[]) AS c(zone_id, path)
                   WHERE c.path = existing.path AND c.zone_id <> existing.zone_id
                 )
                 OR EXISTS (
                   SELECT 1 FROM unnest($2::text[], $3::text[]) AS u(zone_id, path)
                   WHERE u.zone_id <> existing.zone_id
                     AND starts_with(existing.path, u.path || '/')
                 )
               )
             LIMIT 1",
            vec![
                commit.repo_id.as_str().into(),
                upserted.0.into(),
                upserted.1.into(),
                prefixes.0.into(),
                prefixes.1.into(),
            ],
        ))
        .await?;
    match overlap {
        Some(_) => Err(PostgresError::invalid_input(
            "path overlaps with an existing repository path",
        )),
        None => Ok(()),
    }
}

async fn record_path_states(
    tx: &DatabaseTransaction,
    repo_id: &str,
    zone: &ZoneId,
    delta: &ZoneDelta,
    before: &ZoneManifest,
) -> Result<(), PostgresError> {
    let rows = delta
        .ops
        .iter()
        .filter_map(|op| {
            let (entry, deleted) = match op {
                DeltaOp::Upsert {
                    path,
                    mode,
                    object_id,
                    size_bytes,
                } => (
                    ZoneEntry {
                        path: path.clone(),
                        mode: *mode,
                        object_id: *object_id,
                        size_bytes: *size_bytes,
                    },
                    false,
                ),
                DeltaOp::Delete { path } => (before.get(path)?.clone(), true),
            };
            Some(serde_json::json!({
                "path": entry.path.as_str(),
                "mode": mode_text(entry.mode),
                "object_id": entry.object_id.to_hex(),
                "size_bytes": entry.size_bytes,
                "deleted": deleted,
            }))
        })
        .collect::<Vec<_>>();
    tx.execute_raw(statement(
        "INSERT INTO scope_vcs_path_last_seq (
            repo_id, zone_id, path, last_seq, mode, object_id, size_bytes, deleted
         )
         SELECT $1, $2, r.path, $3, r.mode, r.object_id, r.size_bytes, r.deleted
         FROM jsonb_to_recordset($4) AS r(
            path text, mode text, object_id text, size_bytes bigint, deleted boolean
         )
         ON CONFLICT (repo_id, zone_id, path) DO UPDATE SET
            last_seq = EXCLUDED.last_seq, mode = EXCLUDED.mode,
            object_id = EXCLUDED.object_id, size_bytes = EXCLUDED.size_bytes,
            deleted = EXCLUDED.deleted",
        vec![
            repo_id.into(),
            zone.as_str().into(),
            seq_column(delta.zone_seq)?.into(),
            serde_json::Value::Array(rows).into(),
        ],
    ))
    .await?;
    Ok(())
}

async fn write_objects(
    tx: &DatabaseTransaction,
    repo_id: &str,
    slabs: &[NativeSlabWrite],
    objects: &[NativeObjectWrite],
    published: bool,
) -> Result<(), PostgresError> {
    let scope_kind = if published { PUBLISHED } else { DRAFT };
    for slab in slabs {
        tx.execute_raw(statement(
            "INSERT INTO scope_vcs_slabs (
                repo_id, zone_id, slab_id, object_key, scope_kind, min_seq, max_seq,
                compressed_bytes, created_at_unix
             ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, EXTRACT(EPOCH FROM now())::BIGINT)",
            vec![
                repo_id.into(),
                slab.zone.as_str().into(),
                slab.slab_id.as_str().into(),
                slab.object_key.as_str().into(),
                scope_kind.into(),
                seq_column(slab.min_seq)?.into(),
                seq_column(slab.max_seq)?.into(),
                u64_to_i64(slab.compressed_bytes, "slab size")?.into(),
            ],
        ))
        .await?;
    }
    for object in objects {
        let (kind, slab_id, inline): (&str, Option<String>, Option<Vec<u8>>) = match &object.payload
        {
            NativeObjectPayload::Inline(bytes) => ("inline", None, Some(bytes.clone())),
            NativeObjectPayload::Slab(slab_id) => ("slab", Some(slab_id.clone()), None),
        };
        tx.execute_raw(statement(
            "INSERT INTO scope_vcs_objects (
                repo_id, zone_id, object_id, storage_kind, slab_id, inline_bytes, size_bytes,
                published
             ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             ON CONFLICT (repo_id, zone_id, object_id) DO UPDATE SET
                storage_kind = EXCLUDED.storage_kind, slab_id = EXCLUDED.slab_id,
                inline_bytes = EXCLUDED.inline_bytes, size_bytes = EXCLUDED.size_bytes,
                published = EXCLUDED.published
             WHERE NOT scope_vcs_objects.published",
            vec![
                repo_id.into(),
                object.zone.as_str().into(),
                object.object_id.to_hex().into(),
                kind.into(),
                slab_id.into(),
                inline.into(),
                u64_to_i64(object.size_bytes, "object size")?.into(),
                published.into(),
            ],
        ))
        .await?;
    }
    Ok(())
}
