use super::rows::NativeRowExt;
use super::{
    manifests::{ManifestEdit, edit_manifest},
    object_rows::{commit_ops, require_zone_objects, upserted_objects, write_objects},
    rows::{mode_code, seq, seq_column},
};
use crate::db::sql::pg_statement;
use crate::db::{sql::IntColExt, sql::PgConnExt, sql::RowExt};
use crate::{
    db::{NativeVcsStore, sql::encode_json},
    error::PostgresError,
};
use scope_domain::{repo_config::RepoConfig, views::ZoneId};
use scope_vcs::{
    ChangeId, CommittedZone, DeltaOp, FRAME_ENTRY_BYTES, ObjectId, WRAPPED_SLAB_KEY_BYTES,
    ZoneDelta,
};
use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeZoneCommit {
    pub zone: ZoneId,
    pub expected_head: u64,
    pub history_base_seq: Option<u64>,
    pub ops: Vec<DeltaOp>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeSlabObjectWrite {
    pub slab_id: String,
    pub frame_index: u32,
    pub offset_in_frame: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NativeObjectPayload {
    Inline(Vec<u8>),
    Slab(NativeSlabObjectWrite),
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
    pub wrapped_key: [u8; WRAPPED_SLAB_KEY_BYTES],
    pub frame_table: Vec<u8>,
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
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_commit"))]
    pub async fn commit(
        &self,
        commit: NativeCommit,
    ) -> Result<BTreeMap<ZoneId, CommittedZone>, PostgresError> {
        let overlap = overlap_query(&commit);
        let tx = self.begin_locked(&commit.repo_id, "commit").await?;
        let heads = commit_locked(&tx, &commit, overlap).await?;
        tx.commit().await?;
        Ok(heads)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_repository_change_version"))]
    pub async fn repository_change_version(
        &self,
        repo_id: &str,
    ) -> Result<Option<u64>, PostgresError> {
        self.db
            .pg_one(
                "SELECT change_version FROM scope_repositories WHERE id = $1",
                vec![repo_id.into()],
            )
            .await?
            .map(|row| row.seq("change_version"))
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
            .pg_run(
                "UPDATE scope_vcs_zone_frontiers SET policy_digest = $4
                 WHERE repo_id = $1 AND zone_id = $2 AND head_seq = $3
                   AND policy_digest <> $4",
                vec![
                    repo_id.into(),
                    zone.as_str().into(),
                    seq_column(head_seq)?.into(),
                    policy_digest.into(),
                ],
            )
            .await
    }
}

pub(in crate::db) async fn commit_in(
    tx: &DatabaseTransaction,
    commit: &NativeCommit,
) -> Result<BTreeMap<ZoneId, CommittedZone>, PostgresError> {
    let overlap = overlap_query(commit);
    lock_repository(tx, &commit.repo_id).await?;
    commit_locked(tx, commit, overlap).await
}

async fn commit_locked(
    tx: &DatabaseTransaction,
    commit: &NativeCommit,
    overlap: Option<Statement>,
) -> Result<BTreeMap<ZoneId, CommittedZone>, PostgresError> {
    fence_repository(
        tx,
        &commit.repo_id,
        &commit.incarnation_id,
        Some(&commit.repo_config),
    )
    .await?;
    publish_commit(tx, commit, overlap).await
}

pub(super) async fn publish_commit(
    tx: &DatabaseTransaction,
    commit: &NativeCommit,
    overlap: Option<Statement>,
) -> Result<BTreeMap<ZoneId, CommittedZone>, PostgresError> {
    let heads = commit_zones(tx, commit).await?;
    if let Some(query) = overlap
        && tx.query_one_raw(query).await?.is_some()
    {
        return Err(PostgresError::invalid_input(
            "path overlaps with an existing repository path",
        ));
    }
    write_slab_rows(
        tx,
        (&commit.repo_id, &commit.incarnation_id),
        &commit.slabs,
        &heads,
    )
    .await?;
    write_objects(tx, &commit.repo_id, &commit.objects).await?;
    require_zone_objects(tx, &commit.repo_id, commit_ops(commit)).await?;
    publish_slabs(tx, commit, &heads).await?;
    if !heads.is_empty() {
        tx.pg_exec(
            "UPDATE scope_repositories
             SET publication_state = CASE
                     WHEN publication_state = 'AwaitingFirstPush' THEN 'Ready'
                     ELSE publication_state
                 END,
                 change_version = change_version + 1,
                 content_version = change_version + 1
             WHERE id = $1",
            vec![commit.repo_id.as_str().into()],
        )
        .await?;
        let now_unix = u64::try_from(commit.occurred_at_unix).unwrap_or_default();
        super::advance_main(tx, &commit.repo_id, now_unix).await?;
    }
    Ok(heads)
}

pub(super) async fn commit_zones(
    tx: &DatabaseTransaction,
    commit: &NativeCommit,
) -> Result<BTreeMap<ZoneId, CommittedZone>, PostgresError> {
    let repo_seq = seq(tx
        .pg_one(
            "SELECT COALESCE(MAX(last_repo_seq), 0) + 1 AS next
             FROM scope_vcs_zone_frontiers WHERE repo_id = $1",
            vec![commit.repo_id.as_str().into()],
        )
        .await?
        .ok_or_else(|| PostgresError::internal_message("repository sequence is missing"))?
        .col("next")?)?;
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
        .pg_one(
            "SELECT incarnation_id, repo_config FROM scope_repositories
             WHERE id = $1 FOR SHARE",
            vec![repo_id.into()],
        )
        .await?;
    let Some(row) = row else {
        return Err(PostgresError::not_found("repository not found"));
    };
    if row.col::<String>("incarnation_id")? != incarnation_id {
        return Err(PostgresError::not_found("repository not found"));
    }
    let Some(expected) = expected_policy else {
        return Ok(());
    };
    let stored: RepoConfig = row.json("repo_config")?;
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

#[tracing::instrument(name = "native_vcs_lock_wait", skip_all)]
pub(super) async fn lock_repository(
    tx: &DatabaseTransaction,
    repo_id: &str,
) -> Result<(), PostgresError> {
    tx.pg_run(
        "SELECT pg_advisory_xact_lock(
            hashtextextended(current_schema() || ':native-vcs-commit:' || $1, 0)
         )",
        vec![repo_id.into()],
    )
    .await
}

async fn commit_zone(
    tx: &DatabaseTransaction,
    commit: &NativeCommit,
    zone: &NativeZoneCommit,
    repo_seq: u64,
) -> Result<CommittedZone, PostgresError> {
    let repo_id = commit.repo_id.as_str();
    let row = tx
        .pg_one(
            "WITH created AS (
                 INSERT INTO scope_vcs_zone_frontiers (repo_id, zone_id, head_seq, updated_at_unix)
                 VALUES ($1, $2, 0, $3) ON CONFLICT (repo_id, zone_id) DO NOTHING
                 RETURNING head_seq, history_floor_seq
             )
             SELECT head_seq, history_floor_seq FROM created
             UNION ALL
             SELECT head_seq, history_floor_seq FROM scope_vcs_zone_frontiers
             WHERE repo_id = $1 AND zone_id = $2",
            vec![
                repo_id.into(),
                zone.zone.as_str().into(),
                commit.occurred_at_unix.max(0).into(),
            ],
        )
        .await?
        .ok_or_else(|| PostgresError::internal_message("zone frontier disappeared"))?;
    let head = row.seq("head_seq")?;
    let floor = row.seq("history_floor_seq")?;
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
    tx.pg_exec(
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
    )
    .await?;
    record_path_states(tx, repo_id, &zone.zone, &delta).await?;
    tx.pg_exec(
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
    )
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
        .pg_one(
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
        )
        .await?
        .is_some())
}

pub(super) fn overlap_query(commit: &NativeCommit) -> Option<Statement> {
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
        return None;
    }
    Some(pg_statement(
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
    tx.pg_exec(
        "UPDATE scope_vcs_path_versions SET is_latest = FALSE
         WHERE repo_id = $1 AND zone_id = $2 AND path = ANY($3::text[]) AND is_latest",
        vec![repo_id.into(), zone.as_str().into(), paths.into()],
    )
    .await?;
    tx.pg_run(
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
    )
    .await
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
        .pg_exec(
            "DELETE FROM scope_vcs_pending_slabs
             WHERE object_key = ANY($1::text[]) AND NOT reclaiming",
            vec![unique.into_iter().collect::<Vec<_>>().into()],
        )
        .await?
        .rows_affected();
    if cleared != expected {
        return Err(PostgresError::conflict(
            "staged slab expired before commit; retry",
        ));
    }
    Ok(())
}

async fn publish_slabs(
    tx: &DatabaseTransaction,
    commit: &NativeCommit,
    heads: &BTreeMap<ZoneId, CommittedZone>,
) -> Result<(), PostgresError> {
    let (zones, ids) = upserted_objects(commit_ops(commit));
    if ids.is_empty() {
        return Ok(());
    }
    let (head_zones, head_seqs) = heads
        .iter()
        .map(|(zone, head)| Ok((zone.as_str().to_string(), seq_column(head.zone_seq)?)))
        .collect::<Result<(Vec<_>, Vec<_>), PostgresError>>()?;
    tx.pg_run(
        "UPDATE scope_vcs_slabs slab
         SET min_seq = head.seq, max_seq = head.seq
         FROM unnest($4::text[], $5::bigint[]) AS head(zone_id, seq)
         WHERE slab.repo_id = $1 AND slab.zone_id = head.zone_id AND slab.max_seq = 0
           AND slab.slab_id IN (
             SELECT object.slab_id
             FROM unnest($2::text[], $3::text[]) AS landed(zone_id, object_id)
             JOIN scope_vcs_objects object ON object.repo_id = $1
               AND object.zone_id = landed.zone_id AND object.object_id = landed.object_id
             WHERE landed.zone_id = head.zone_id AND object.storage_kind = 'slab'
           )",
        vec![
            commit.repo_id.as_str().into(),
            zones.into(),
            ids.into(),
            head_zones.into(),
            head_seqs.into(),
        ],
    )
    .await
}

pub(super) async fn write_slab_rows(
    tx: &DatabaseTransaction,
    (repo_id, incarnation_id): (&str, &str),
    slabs: &[NativeSlabWrite],
    heads: &BTreeMap<ZoneId, CommittedZone>,
) -> Result<(), PostgresError> {
    let keys = slabs
        .iter()
        .map(|slab| slab.object_key.clone())
        .collect::<Vec<_>>();
    clear_pending_slabs(tx, &keys).await?;
    for slab in slabs {
        let seq = seq_column(heads.get(&slab.zone).map_or(0, |head| head.zone_seq))?;
        let key_version = i16::try_from(slab.key_version)
            .map_err(|_| PostgresError::invalid_input("slab key version is out of range"))?;
        if !slab.frame_table.len().is_multiple_of(FRAME_ENTRY_BYTES) {
            return Err(PostgresError::invalid_input(
                "slab frame table length is invalid",
            ));
        }
        tx.pg_exec(
            "INSERT INTO scope_vcs_slabs (
                repo_id, incarnation_id, zone_id, slab_id, object_key, key_version, min_seq,
                max_seq, compressed_bytes, created_at_unix, wrapped_key, frame_table
             ) VALUES (
                $1, $8, $2, $3, $4, $5, $6, $6, $7, EXTRACT(EPOCH FROM now())::BIGINT, $9, $10
             )",
            vec![
                repo_id.into(),
                slab.zone.as_str().into(),
                slab.slab_id.as_str().into(),
                slab.object_key.as_str().into(),
                key_version.into(),
                seq.into(),
                slab.compressed_bytes.to_i64("slab size")?.into(),
                incarnation_id.into(),
                slab.wrapped_key.to_vec().into(),
                slab.frame_table.clone().into(),
            ],
        )
        .await?;
    }
    Ok(())
}
