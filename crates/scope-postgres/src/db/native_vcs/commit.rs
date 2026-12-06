use super::rows::{mode_text, seq, seq_column};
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
    pub key_version: u32,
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
    pub policy_digest: String,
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
        let repo_seq = seq(tx
            .query_one_raw(statement(
                "SELECT COALESCE(MAX(last_repo_seq), 0) + 1 AS next
                 FROM scope_vcs_zone_frontiers WHERE repo_id = $1",
                vec![commit.repo_id.as_str().into()],
            ))
            .await?
            .ok_or_else(|| PostgresError::internal_message("repository sequence is missing"))?
            .try_get("", "next")?)?;
        let mut zones = commit.zones.iter().collect::<Vec<_>>();
        zones.sort_by(|left, right| left.zone.cmp(&right.zone));
        let mut heads = BTreeMap::new();
        for zone in zones {
            let next = commit_zone(&tx, &commit, zone, repo_seq).await?;
            heads.insert(zone.zone.clone(), next);
        }
        reject_path_overlaps(&tx, &commit).await?;
        write_slabs(&tx, &commit.repo_id, &commit.slabs, &heads).await?;
        write_objects(&tx, &commit.repo_id, &commit.objects).await?;
        if !heads.is_empty() {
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

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_mark_policy"))]
    pub async fn mark_policy_digest(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        head_seq: u64,
        policy_digest: &str,
    ) -> Result<(), PostgresError> {
        self.db
            .execute_raw(statement(
                "UPDATE scope_vcs_zone_frontiers SET policy_digest = $4
                 WHERE repo_id = $1 AND zone_id = $2 AND head_seq = $3
                   AND policy_digest <> $4",
                vec![
                    repo_id.into(),
                    zone.as_str().into(),
                    seq_column(head_seq)?.into(),
                    policy_digest.into(),
                ],
            ))
            .await?;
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
    repo_seq: u64,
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
             WHERE repo_id = $1 AND zone_id = $2",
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
            repo_id, zone_id, zone_seq, repo_seq, change_id, parent_seq, author_id, message,
            occurred_at_unix, ops_json
         ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        vec![
            repo_id.into(),
            zone.zone.as_str().into(),
            seq_column(delta.zone_seq)?.into(),
            seq_column(repo_seq)?.into(),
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
         SET head_seq = $3, manifest_id = $4, manifest_bytes = $5, updated_at_unix = $6,
             last_change_id = $7, last_repo_seq = $8,
             policy_digest = CASE WHEN head_seq = 0 OR policy_digest = $9 THEN $9
                                  ELSE policy_digest END
         WHERE repo_id = $1 AND zone_id = $2",
        vec![
            repo_id.into(),
            zone.zone.as_str().into(),
            seq_column(delta.zone_seq)?.into(),
            manifest_id.to_hex().into(),
            encoded.into(),
            commit.occurred_at_unix.max(0).into(),
            commit.change_id.to_hex().into(),
            seq_column(repo_seq)?.into(),
            commit.policy_digest.as_str().into(),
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
            r#"SELECT 1 AS overlap
             FROM unnest($4::text[], $5::text[]) AS c(zone_id, path)
             JOIN scope_vcs_path_last_seq existing ON existing.repo_id = $1
               AND existing.path COLLATE "C" = c.path COLLATE "C"
               AND existing.zone_id <> c.zone_id AND NOT existing.deleted
             UNION ALL
             SELECT 1 AS overlap
             FROM unnest($2::text[], $3::text[]) AS u(zone_id, path)
             JOIN scope_vcs_path_last_seq existing ON existing.repo_id = $1
               AND existing.path COLLATE "C" >= (u.path || '/') COLLATE "C"
               AND existing.path COLLATE "C" < (u.path || '0') COLLATE "C"
               AND existing.zone_id <> u.zone_id AND NOT existing.deleted
             LIMIT 1"#,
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

async fn write_slabs(
    tx: &DatabaseTransaction,
    repo_id: &str,
    slabs: &[NativeSlabWrite],
    heads: &BTreeMap<ZoneId, u64>,
) -> Result<(), PostgresError> {
    for slab in slabs {
        let seq = seq_column(heads.get(&slab.zone).copied().unwrap_or(0))?;
        let key_version = i16::try_from(slab.key_version)
            .map_err(|_| PostgresError::invalid_input("slab key version is out of range"))?;
        tx.execute_raw(statement(
            "INSERT INTO scope_vcs_slabs (
                repo_id, zone_id, slab_id, object_key, key_version, min_seq, max_seq,
                compressed_bytes, created_at_unix
             ) VALUES ($1, $2, $3, $4, $5, $6, $6, $7, EXTRACT(EPOCH FROM now())::BIGINT)",
            vec![
                repo_id.into(),
                slab.zone.as_str().into(),
                slab.slab_id.as_str().into(),
                slab.object_key.as_str().into(),
                key_version.into(),
                seq.into(),
                u64_to_i64(slab.compressed_bytes, "slab size")?.into(),
            ],
        ))
        .await?;
    }
    Ok(())
}

async fn write_objects(
    tx: &DatabaseTransaction,
    repo_id: &str,
    objects: &[NativeObjectWrite],
) -> Result<(), PostgresError> {
    if objects.is_empty() {
        return Ok(());
    }
    let mut zones = Vec::with_capacity(objects.len());
    let mut ids = Vec::with_capacity(objects.len());
    let mut kinds = Vec::with_capacity(objects.len());
    let mut slab_ids = Vec::with_capacity(objects.len());
    let mut inline = Vec::with_capacity(objects.len());
    let mut sizes = Vec::with_capacity(objects.len());
    for object in objects {
        zones.push(object.zone.as_str().to_string());
        ids.push(object.object_id.to_hex());
        let (kind, slab_id, bytes) = match &object.payload {
            NativeObjectPayload::Inline(bytes) => ("inline", String::new(), bytes.clone()),
            NativeObjectPayload::Slab(slab_id) => ("slab", slab_id.clone(), Vec::new()),
        };
        kinds.push(kind.to_string());
        slab_ids.push(slab_id);
        inline.push(bytes);
        sizes.push(u64_to_i64(object.size_bytes, "object size")?);
    }
    tx.execute_raw(statement(
        "INSERT INTO scope_vcs_objects (
            repo_id, zone_id, object_id, storage_kind, slab_id, inline_bytes, size_bytes
         )
         SELECT $1, o.zone_id, o.object_id, o.kind,
                CASE WHEN o.kind = 'slab' THEN o.slab_id END,
                CASE WHEN o.kind = 'inline' THEN o.inline_bytes END,
                o.size_bytes
         FROM unnest($2::text[], $3::text[], $4::text[], $5::text[], $6::bytea[], $7::bigint[])
              AS o(zone_id, object_id, kind, slab_id, inline_bytes, size_bytes)
         ON CONFLICT (repo_id, zone_id, object_id) DO NOTHING",
        vec![
            repo_id.into(),
            zones.into(),
            ids.into(),
            kinds.into(),
            slab_ids.into(),
            inline.into(),
            sizes.into(),
        ],
    ))
    .await?;
    Ok(())
}
