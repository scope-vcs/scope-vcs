use super::{
    manifests::{ManifestEdit, edit_manifest},
    rows::{mode_code, seq, seq_column},
};
use crate::{
    db::{
        NativeVcsStore,
        integer_columns::u64_to_i64,
        json::{decode_json, encode_json},
    },
    error::PostgresError,
};
use scope_domain::{repo_config::RepoConfig, views::ZoneId};
use scope_vcs::{ChangeId, CommittedZone, DeltaOp, ObjectId, ZoneDelta};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseTransaction, Statement, TransactionTrait, Value,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeZoneCommit {
    pub zone: ZoneId,
    pub expected_head: u64,
    pub history_base_seq: Option<u64>,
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
    pub incarnation_id: String,
    pub repo_config: RepoConfig,
    pub change_id: ChangeId,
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
    ) -> Result<BTreeMap<ZoneId, CommittedZone>, PostgresError> {
        let tx = self.db.begin().await?;
        lock_repository(&tx, &commit.repo_id).await?;
        fence_repository(
            &tx,
            &commit.repo_id,
            &commit.incarnation_id,
            Some(&commit.repo_config),
        )
        .await?;
        let heads = commit_zones(&tx, &commit).await?;
        reject_path_overlaps(&tx, &commit).await?;
        write_slabs(&tx, &commit, &heads).await?;
        write_objects(&tx, &commit.repo_id, &commit.objects).await?;
        require_objects(&tx, &commit).await?;
        if !heads.is_empty() {
            tx.execute_raw(statement(
                "UPDATE scope_repositories
                 SET publication_state = CASE
                         WHEN publication_state = 'AwaitingFirstPush' THEN 'Ready'
                         ELSE publication_state
                     END,
                     change_version = change_version + 1,
                     content_version = change_version + 1
                 WHERE id = $1",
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

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_repository_change_version"))]
    pub async fn repository_change_version(
        &self,
        repo_id: &str,
    ) -> Result<Option<u64>, PostgresError> {
        self.db
            .query_one_raw(statement(
                "SELECT change_version FROM scope_repositories WHERE id = $1",
                vec![repo_id.into()],
            ))
            .await?
            .map(|row| seq(row.try_get("", "change_version")?))
            .transpose()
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

pub(super) async fn commit_zones(
    tx: &DatabaseTransaction,
    commit: &NativeCommit,
) -> Result<BTreeMap<ZoneId, CommittedZone>, PostgresError> {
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
        let next = commit_zone(tx, commit, zone, repo_seq).await?;
        heads.insert(zone.zone.clone(), next);
    }
    Ok(heads)
}

pub(super) async fn fence_repository(
    tx: &DatabaseTransaction,
    repo_id: &str,
    incarnation_id: &str,
    expected_policy: Option<&RepoConfig>,
) -> Result<(), PostgresError> {
    let row = tx
        .query_one_raw(statement(
            "SELECT incarnation_id, vcs_backend, repo_config FROM scope_repositories
             WHERE id = $1 FOR SHARE",
            vec![repo_id.into()],
        ))
        .await?;
    let Some(row) = row else {
        return Err(PostgresError::not_found("repository not found"));
    };
    if row.try_get::<String>("", "incarnation_id")? != incarnation_id {
        return Err(PostgresError::not_found("repository not found"));
    }
    if row.try_get::<String>("", "vcs_backend")? != "native" {
        return Err(PostgresError::conflict(
            "repository does not use native Scope VCS",
        ));
    }
    let Some(expected) = expected_policy else {
        return Ok(());
    };
    let stored: RepoConfig = decode_json(row.try_get("", "repo_config")?)?;
    if stored.files != expected.files
        || stored.views() != expected.views()
        || stored.history != expected.history
    {
        return Err(PostgresError::conflict(
            "repository visibility policy changed during the push; prepare again",
        ));
    }
    Ok(())
}

pub(super) async fn lock_repository(
    tx: &DatabaseTransaction,
    repo_id: &str,
) -> Result<(), PostgresError> {
    tx.execute_raw(statement(
        "SELECT pg_advisory_xact_lock(
            hashtextextended(current_schema() || ':native-vcs-commit:' || $1, 0)
         )",
        vec![repo_id.into()],
    ))
    .await?;
    Ok(())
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
) -> Result<CommittedZone, PostgresError> {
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
            "SELECT head_seq, history_floor_seq FROM scope_vcs_zone_frontiers
             WHERE repo_id = $1 AND zone_id = $2",
            vec![repo_id.into(), zone.zone.as_str().into()],
        ))
        .await?
        .ok_or_else(|| PostgresError::internal_message("zone frontier disappeared"))?;
    let head = seq(row.try_get("", "head_seq")?)?;
    let floor = seq(row.try_get("", "history_floor_seq")?)?;
    let pruned = |seq: u64| floor > 0 && seq <= floor;
    if zone.history_base_seq.is_some_and(pruned) {
        return Err(history_pruned(&zone.zone, floor));
    }
    if head != zone.expected_head {
        if pruned(zone.expected_head) {
            return Err(history_pruned(&zone.zone, floor));
        }
        if zone.expected_head > head
            || paths_moved_since(tx, repo_id, zone, zone.expected_head).await?
        {
            return Err(PostgresError::conflict(format!(
                "zone {} moved to sequence {head}; sync and retry",
                zone.zone
            )));
        }
    }
    let delta = ZoneDelta {
        zone_seq: head + 1,
        change_id: commit.change_id,
        parent_seq: head,
        author_id: commit.author_id.clone(),
        message: commit.message.clone(),
        occurred_at_unix: commit.occurred_at_unix,
        ops: ZoneDelta::sorted_ops(zone.ops.clone()),
    };
    edit_manifest(
        tx,
        repo_id,
        &zone.zone,
        ManifestEdit::Apply(delta.clone()),
        commit.occurred_at_unix,
    )
    .await?;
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
    record_path_states(tx, repo_id, &zone.zone, &delta).await?;
    tx.execute_raw(statement(
        "UPDATE scope_vcs_zone_frontiers
         SET head_seq = $3, updated_at_unix = $4, last_change_id = $5, last_repo_seq = $6,
             policy_digest = CASE WHEN head_seq = 0 OR policy_digest = $7 THEN $7
                                  ELSE policy_digest END
         WHERE repo_id = $1 AND zone_id = $2",
        vec![
            repo_id.into(),
            zone.zone.as_str().into(),
            seq_column(delta.zone_seq)?.into(),
            commit.occurred_at_unix.max(0).into(),
            commit.change_id.to_hex().into(),
            seq_column(repo_seq)?.into(),
            commit.policy_digest.as_str().into(),
        ],
    ))
    .await?;
    Ok(CommittedZone {
        parent_seq: delta.parent_seq,
        zone_seq: delta.zone_seq,
    })
}

fn history_pruned(zone: &ZoneId, floor: u64) -> PostgresError {
    PostgresError::conflict(format!(
        "zone {zone} history through sequence {floor} was rebuilt or pruned; clone again with scope clone --native"
    ))
}

fn ancestors(path: &str) -> Vec<String> {
    path.match_indices('/')
        .filter(|(index, _)| *index > 0)
        .map(|(index, _)| path[..index].to_string())
        .collect()
}

async fn paths_moved_since(
    tx: &DatabaseTransaction,
    repo_id: &str,
    zone: &NativeZoneCommit,
    since_seq: u64,
) -> Result<bool, PostgresError> {
    let touched = zone
        .ops
        .iter()
        .map(|op| op.path().as_str().to_string())
        .collect::<Vec<_>>();
    let guarded = touched
        .iter()
        .flat_map(|path| ancestors(path).into_iter().chain([path.clone()]))
        .collect::<Vec<_>>();
    Ok(tx
        .query_one_raw(statement(
            r#"SELECT 1 AS moved
             FROM scope_vcs_path_versions moved
             WHERE moved.repo_id = $1 AND moved.zone_id = $2 AND moved.zone_seq > $3
               AND (
                 moved.path = ANY($4::text[])
                 OR EXISTS (
                   SELECT 1 FROM unnest($5::text[]) AS touched(path)
                   WHERE moved.path COLLATE "C" >= (touched.path || '/') COLLATE "C"
                     AND moved.path COLLATE "C" < (touched.path || '0') COLLATE "C"
                 )
               )
             LIMIT 1"#,
            vec![
                repo_id.into(),
                zone.zone.as_str().into(),
                seq_column(since_seq)?.into(),
                guarded.into(),
                touched.into(),
            ],
        ))
        .await?
        .is_some())
}

async fn reject_path_overlaps(
    tx: &DatabaseTransaction,
    commit: &NativeCommit,
) -> Result<(), PostgresError> {
    let mut upserted = Vec::<String>::new();
    let mut prefixes = (
        Vec::<String>::new(),
        Vec::<String>::new(),
        Vec::<bool>::new(),
    );
    for zone in &commit.zones {
        for op in &zone.ops {
            let DeltaOp::Upsert { path, .. } = op else {
                continue;
            };
            upserted.push(path.as_str().to_string());
            for (candidate, strict) in ancestors(path.as_str())
                .into_iter()
                .map(|ancestor| (ancestor, true))
                .chain([(path.as_str().to_string(), false)])
            {
                prefixes.0.push(zone.zone.as_str().to_string());
                prefixes.1.push(candidate);
                prefixes.2.push(strict);
            }
        }
    }
    if upserted.is_empty() {
        return Ok(());
    }
    let overlap = tx
        .query_one_raw(statement(
            r#"SELECT 1 AS overlap
             FROM unnest($3::text[], $4::text[], $5::bool[]) AS c(zone_id, path, strict)
             JOIN scope_vcs_path_versions existing ON existing.repo_id = $1
               AND existing.path COLLATE "C" = c.path COLLATE "C"
               AND (c.strict OR existing.zone_id <> c.zone_id)
               AND existing.is_latest AND NOT existing.deleted
             UNION ALL
             SELECT 1 AS overlap
             FROM unnest($2::text[]) AS u(path)
             JOIN scope_vcs_path_versions existing ON existing.repo_id = $1
               AND existing.path COLLATE "C" >= (u.path || '/') COLLATE "C"
               AND existing.path COLLATE "C" < (u.path || '0') COLLATE "C"
               AND existing.is_latest AND NOT existing.deleted
             LIMIT 1"#,
            vec![
                commit.repo_id.as_str().into(),
                upserted.into(),
                prefixes.0.into(),
                prefixes.1.into(),
                prefixes.2.into(),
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
) -> Result<(), PostgresError> {
    let paths = delta
        .ops
        .iter()
        .map(|op| op.path().as_str().to_string())
        .collect::<Vec<_>>();
    let rows = delta
        .ops
        .iter()
        .map(|op| match op {
            DeltaOp::Upsert {
                path,
                mode,
                object_id,
                size_bytes,
            } => serde_json::json!({
                "path": path.as_str(),
                "mode": mode_code(*mode),
                "object_id": object_id.to_hex(),
                "size_bytes": size_bytes,
                "deleted": false,
            }),
            DeltaOp::Delete { path } => serde_json::json!({
                "path": path.as_str(),
                "mode": null,
                "object_id": null,
                "size_bytes": null,
                "deleted": true,
            }),
        })
        .collect::<Vec<_>>();
    tx.execute_raw(statement(
        "UPDATE scope_vcs_path_versions SET is_latest = FALSE
         WHERE repo_id = $1 AND zone_id = $2 AND path = ANY($3::text[]) AND is_latest",
        vec![repo_id.into(), zone.as_str().into(), paths.into()],
    ))
    .await?;
    tx.execute_raw(statement(
        "INSERT INTO scope_vcs_path_versions (
            repo_id, zone_id, path, zone_seq, mode, object_id, size_bytes, deleted, is_latest
         )
         SELECT $1, $2, r.path, $3, r.mode, r.object_id, r.size_bytes, r.deleted, TRUE
         FROM jsonb_to_recordset($4) AS r(
            path text, mode smallint, object_id text, size_bytes bigint, deleted boolean
         )",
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

pub(super) async fn clear_pending_slabs(
    tx: &DatabaseTransaction,
    object_keys: &[String],
) -> Result<(), PostgresError> {
    let unique = object_keys.iter().cloned().collect::<BTreeSet<_>>();
    if unique.is_empty() {
        return Ok(());
    }
    let expected = unique.len() as u64;
    let cleared = tx
        .execute_raw(statement(
            "DELETE FROM scope_vcs_pending_slabs
             WHERE object_key = ANY($1::text[]) AND NOT reclaiming",
            vec![unique.into_iter().collect::<Vec<_>>().into()],
        ))
        .await?
        .rows_affected();
    if cleared != expected {
        return Err(PostgresError::conflict(
            "staged slab expired before commit; retry",
        ));
    }
    Ok(())
}

pub(super) async fn write_slabs(
    tx: &DatabaseTransaction,
    commit: &NativeCommit,
    heads: &BTreeMap<ZoneId, CommittedZone>,
) -> Result<(), PostgresError> {
    let keys = commit
        .slabs
        .iter()
        .map(|slab| slab.object_key.clone())
        .collect::<Vec<_>>();
    clear_pending_slabs(tx, &keys).await?;
    for slab in &commit.slabs {
        let seq = seq_column(heads.get(&slab.zone).map_or(0, |head| head.zone_seq))?;
        let key_version = i16::try_from(slab.key_version)
            .map_err(|_| PostgresError::invalid_input("slab key version is out of range"))?;
        tx.execute_raw(statement(
            "INSERT INTO scope_vcs_slabs (
                repo_id, incarnation_id, zone_id, slab_id, object_key, key_version, min_seq,
                max_seq, compressed_bytes, created_at_unix
             ) VALUES ($1, $8, $2, $3, $4, $5, $6, $6, $7, EXTRACT(EPOCH FROM now())::BIGINT)",
            vec![
                commit.repo_id.as_str().into(),
                slab.zone.as_str().into(),
                slab.slab_id.as_str().into(),
                slab.object_key.as_str().into(),
                key_version.into(),
                seq.into(),
                u64_to_i64(slab.compressed_bytes, "slab size")?.into(),
                commit.incarnation_id.as_str().into(),
            ],
        ))
        .await?;
    }
    Ok(())
}

pub(super) async fn require_objects(
    tx: &DatabaseTransaction,
    commit: &NativeCommit,
) -> Result<(), PostgresError> {
    let (zones, ids): (Vec<String>, Vec<String>) = commit
        .zones
        .iter()
        .flat_map(|zone| {
            zone.ops.iter().filter_map(|op| match op {
                DeltaOp::Upsert { object_id, .. } => {
                    Some((zone.zone.as_str().to_string(), object_id.to_hex()))
                }
                DeltaOp::Delete { .. } => None,
            })
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .unzip();
    if ids.is_empty() {
        return Ok(());
    }
    let missing = tx
        .query_one_raw(statement(
            "SELECT 1 AS missing
             FROM unnest($2::text[], $3::text[]) AS wanted(zone_id, object_id)
             WHERE NOT EXISTS (
               SELECT 1 FROM scope_vcs_objects object
               WHERE object.repo_id = $1 AND object.zone_id = wanted.zone_id
                 AND object.object_id = wanted.object_id
             )
             LIMIT 1",
            vec![commit.repo_id.as_str().into(), zones.into(), ids.into()],
        ))
        .await?;
    match missing {
        Some(_) => Err(PostgresError::conflict(
            "an object this change reuses was pruned before it landed; retry",
        )),
        None => Ok(()),
    }
}

pub(super) async fn write_objects(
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
