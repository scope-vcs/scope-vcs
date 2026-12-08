use super::rows::{object_id, seq, zone, zone_ids};
use crate::{
    db::{
        NativeVcsStore,
        integer_columns::{i64_to_u64, u64_to_i64},
    },
    error::PostgresError,
};
use scope_domain::views::ZoneId;
use scope_vcs::{
    ManifestChunk, ManifestChunking, ObjectId, ZoneDelta, ZoneManifest, chunked_manifest_root,
    concat_chunks, group_ops_by_chunk, manifest_id, owning_chunk, remove_paths,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction, Statement, Value};
use std::collections::{BTreeMap, BTreeSet};

const CHUNKED: &str = "chunked";
const CHUNKING: ManifestChunking = ManifestChunking::DEFAULT;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeManifestChunkMeta {
    pub key: String,
    pub chunk_id: ObjectId,
    pub entry_count: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeManifestIndex {
    pub head_seq: u64,
    pub chunks: Vec<NativeManifestChunkMeta>,
}

pub(super) enum ManifestEdit {
    Apply(ZoneDelta),
    Remove(Vec<String>),
}

impl ManifestEdit {
    fn is_empty(&self) -> bool {
        match self {
            Self::Apply(delta) => delta.ops.is_empty(),
            Self::Remove(paths) => paths.is_empty(),
        }
    }

    fn apply(&self, manifest: ZoneManifest) -> Result<ZoneManifest, PostgresError> {
        match self {
            Self::Apply(delta) if delta.ops.is_empty() => Ok(manifest),
            Self::Apply(delta) => manifest
                .apply_delta(delta)
                .map_err(PostgresError::invalid_input),
            Self::Remove(paths) => Ok(remove_paths(manifest, paths)),
        }
    }

    fn by_chunk(&self, keys: &[String]) -> Result<Vec<(usize, Self)>, PostgresError> {
        match self {
            Self::Apply(delta) => Ok(group_ops_by_chunk(keys, delta)
                .map_err(PostgresError::invalid_input)?
                .into_iter()
                .map(|(index, delta)| (index, Self::Apply(delta)))
                .collect()),
            Self::Remove(paths) => {
                let mut groups = BTreeMap::<usize, Vec<String>>::new();
                for path in paths {
                    groups
                        .entry(owning_chunk(keys, path))
                        .or_default()
                        .push(path.clone());
                }
                Ok(groups
                    .into_iter()
                    .map(|(i, p)| (i, Self::Remove(p)))
                    .collect())
            }
        }
    }
}

fn statement(sql: &str, values: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

fn count(value: usize) -> Result<i64, PostgresError> {
    u64_to_i64(value as u64, "manifest entry count")
}

fn decode(bytes: &[u8]) -> Result<ZoneManifest, PostgresError> {
    ZoneManifest::decode_canonical(bytes).map_err(PostgresError::internal)
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_manifest_indexes"))]
    pub async fn zone_manifest_indexes(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
    ) -> Result<BTreeMap<ZoneId, NativeManifestIndex>, PostgresError> {
        let mut indexes = zones
            .iter()
            .map(|zone| (zone.clone(), NativeManifestIndex::default()))
            .collect::<BTreeMap<_, _>>();
        for row in self
            .db
            .query_all_raw(statement(
                "SELECT frontier.zone_id, frontier.head_seq,
                        COALESCE(chunk.chunk_key, '') AS chunk_key,
                        COALESCE(chunk.chunk_id, manifest.manifest_id) AS chunk_id,
                        COALESCE(chunk.entry_count, manifest.entry_count) AS entry_count
                 FROM scope_vcs_zone_frontiers frontier
                 LEFT JOIN scope_vcs_zone_manifests manifest
                   ON manifest.repo_id = frontier.repo_id AND manifest.zone_id = frontier.zone_id
                 LEFT JOIN scope_vcs_manifest_chunks chunk
                   ON manifest.layout = 'chunked' AND chunk.repo_id = manifest.repo_id
                  AND chunk.zone_id = manifest.zone_id
                 WHERE frontier.repo_id = $1 AND frontier.zone_id = ANY($2::text[])
                 ORDER BY frontier.zone_id, chunk_key COLLATE \"C\"",
                vec![repo_id.into(), zone_ids(zones).into()],
            ))
            .await?
        {
            let index = indexes
                .entry(zone(row.try_get("", "zone_id")?)?)
                .or_default();
            index.head_seq = seq(row.try_get("", "head_seq")?)?;
            let Some(chunk_id) = row.try_get::<Option<String>>("", "chunk_id")? else {
                continue;
            };
            index.chunks.push(NativeManifestChunkMeta {
                key: row.try_get("", "chunk_key")?,
                chunk_id: object_id(&chunk_id)?,
                entry_count: i64_to_u64(row.try_get("", "entry_count")?, "manifest entries")?,
            });
        }
        Ok(indexes)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_manifest_chunks"))]
    pub async fn zone_manifest_chunks(
        &self,
        repo_id: &str,
        zone: &ZoneId,
        keys: &[String],
    ) -> Result<BTreeMap<String, Vec<u8>>, PostgresError> {
        self.db
            .query_all_raw(statement(
                "SELECT chunk_key, chunk_bytes FROM scope_vcs_manifest_chunks
                 WHERE repo_id = $1 AND zone_id = $2 AND chunk_key = ANY($3::text[])
                 UNION ALL
                 SELECT '' AS chunk_key, manifest_bytes AS chunk_bytes
                 FROM scope_vcs_zone_manifests
                 WHERE repo_id = $1 AND zone_id = $2 AND layout = 'whole'
                   AND '' = ANY($3::text[])",
                vec![repo_id.into(), zone.as_str().into(), keys.to_vec().into()],
            ))
            .await?
            .into_iter()
            .map(|row| {
                Ok((
                    row.try_get("", "chunk_key")?,
                    row.try_get("", "chunk_bytes")?,
                ))
            })
            .collect()
    }
}

pub(super) async fn assembled_manifest<C: ConnectionTrait>(
    db: &C,
    repo_id: &str,
    zone: &ZoneId,
) -> Result<(ObjectId, Vec<u8>), PostgresError> {
    let chunks = db
        .query_all_raw(statement(
            "SELECT chunk_bytes FROM scope_vcs_manifest_chunks
             WHERE repo_id = $1 AND zone_id = $2
             ORDER BY chunk_key",
            vec![repo_id.into(), zone.as_str().into()],
        ))
        .await?
        .into_iter()
        .map(|row| decode(&row.try_get::<Vec<u8>>("", "chunk_bytes")?))
        .collect::<Result<Vec<_>, _>>()?;
    let bytes = concat_chunks(chunks)
        .map_err(PostgresError::internal)?
        .encode_canonical();
    Ok((manifest_id(&bytes), bytes))
}

pub(super) async fn edit_manifest(
    tx: &DatabaseTransaction,
    repo_id: &str,
    zone: &ZoneId,
    edit: ManifestEdit,
    occurred_at_unix: i64,
) -> Result<(), PostgresError> {
    let stored = tx
        .query_one_raw(statement(
            "SELECT layout, manifest_bytes FROM scope_vcs_zone_manifests
             WHERE repo_id = $1 AND zone_id = $2",
            vec![repo_id.into(), zone.as_str().into()],
        ))
        .await?;
    let now = occurred_at_unix.max(0);
    let Some(row) = stored else {
        if matches!(edit, ManifestEdit::Remove(_)) {
            return Ok(());
        }
        return write_edited(tx, repo_id, zone, &edit, ZoneManifest::empty(), now).await;
    };
    if row.try_get::<String>("", "layout")? == CHUNKED {
        return edit_chunks(tx, repo_id, zone, &edit, now).await;
    }
    let current = match row.try_get::<Option<Vec<u8>>>("", "manifest_bytes")? {
        Some(bytes) => decode(&bytes)?,
        None => ZoneManifest::empty(),
    };
    write_edited(tx, repo_id, zone, &edit, current, now).await
}

async fn upsert_manifest_row(
    tx: &DatabaseTransaction,
    repo_id: &str,
    zone: &ZoneId,
    manifest_id: ObjectId,
    bytes: Option<Vec<u8>>,
    entries: u64,
    now: i64,
) -> Result<(), PostgresError> {
    let layout = if bytes.is_some() { "whole" } else { CHUNKED };
    tx.execute_raw(statement(
        "INSERT INTO scope_vcs_zone_manifests (
            repo_id, zone_id, manifest_id, manifest_bytes, updated_at_unix, layout, entry_count
         ) VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (repo_id, zone_id) DO UPDATE SET
            manifest_id = EXCLUDED.manifest_id, manifest_bytes = EXCLUDED.manifest_bytes,
            updated_at_unix = EXCLUDED.updated_at_unix, layout = EXCLUDED.layout,
            entry_count = EXCLUDED.entry_count",
        vec![
            repo_id.into(),
            zone.as_str().into(),
            manifest_id.to_hex().into(),
            bytes.into(),
            now.into(),
            layout.into(),
            u64_to_i64(entries, "manifest entry count")?.into(),
        ],
    ))
    .await?;
    Ok(())
}

async fn write_edited(
    tx: &DatabaseTransaction,
    repo_id: &str,
    zone: &ZoneId,
    edit: &ManifestEdit,
    current: ZoneManifest,
    now: i64,
) -> Result<(), PostgresError> {
    let next = edit.apply(current)?;
    if CHUNKING.should_chunk(next.len()) {
        let chunks = CHUNKING.split(String::new(), next);
        return write_chunked(tx, repo_id, zone, &[], &chunks, None, now).await;
    }
    let encoded = next.encode_canonical();
    upsert_manifest_row(
        tx,
        repo_id,
        zone,
        manifest_id(&encoded),
        Some(encoded),
        next.len() as u64,
        now,
    )
    .await
}

async fn chunk_metas(
    tx: &DatabaseTransaction,
    repo_id: &str,
    zone: &ZoneId,
) -> Result<BTreeMap<String, (ObjectId, u64)>, PostgresError> {
    tx.query_all_raw(statement(
        "SELECT chunk_key, chunk_id, entry_count FROM scope_vcs_manifest_chunks
         WHERE repo_id = $1 AND zone_id = $2",
        vec![repo_id.into(), zone.as_str().into()],
    ))
    .await?
    .into_iter()
    .map(|row| {
        Ok((
            row.try_get("", "chunk_key")?,
            (
                object_id(&row.try_get::<String>("", "chunk_id")?)?,
                i64_to_u64(row.try_get("", "entry_count")?, "manifest entries")?,
            ),
        ))
    })
    .collect()
}

async fn edit_chunks(
    tx: &DatabaseTransaction,
    repo_id: &str,
    zone: &ZoneId,
    edit: &ManifestEdit,
    now: i64,
) -> Result<(), PostgresError> {
    if edit.is_empty() {
        return Ok(());
    }
    let metas = chunk_metas(tx, repo_id, zone).await?;
    let keys = metas.keys().cloned().collect::<Vec<_>>();
    if keys.is_empty() {
        return Err(PostgresError::internal_message(format!(
            "chunked manifest for zone {zone} has no chunks"
        )));
    }
    let groups = edit.by_chunk(&keys)?;
    let dirty = groups
        .iter()
        .map(|(index, _)| keys[*index].clone())
        .collect::<Vec<_>>();
    let mut stored = tx
        .query_all_raw(statement(
            "SELECT chunk_key, chunk_bytes FROM scope_vcs_manifest_chunks
             WHERE repo_id = $1 AND zone_id = $2 AND chunk_key = ANY($3::text[])",
            vec![repo_id.into(), zone.as_str().into(), dirty.clone().into()],
        ))
        .await?
        .into_iter()
        .map(|row| {
            Ok((
                row.try_get::<String>("", "chunk_key")?,
                row.try_get::<Vec<u8>>("", "chunk_bytes")?,
            ))
        })
        .collect::<Result<BTreeMap<_, _>, PostgresError>>()?;
    let mut rewritten = Vec::new();
    for (index, chunk_edit) in groups {
        let key = keys[index].clone();
        let bytes = stored.remove(&key).ok_or_else(|| {
            PostgresError::internal_message("a native manifest chunk disappeared")
        })?;
        rewritten.extend(CHUNKING.rechunk(key, chunk_edit.apply(decode(&bytes)?)?));
    }
    write_chunked(tx, repo_id, zone, &dirty, &rewritten, Some(metas), now).await
}

async fn write_chunked(
    tx: &DatabaseTransaction,
    repo_id: &str,
    zone: &ZoneId,
    replaced: &[String],
    chunks: &[ManifestChunk],
    existing: Option<BTreeMap<String, (ObjectId, u64)>>,
    now: i64,
) -> Result<(), PostgresError> {
    let mut metas = existing.unwrap_or_default();
    for key in replaced {
        metas.remove(key);
    }
    let mut keys = Vec::with_capacity(chunks.len());
    let mut ids = Vec::with_capacity(chunks.len());
    let mut counts = Vec::with_capacity(chunks.len());
    let mut payloads = Vec::with_capacity(chunks.len());
    for chunk in chunks {
        let (id, bytes) = chunk.encode();
        metas.insert(chunk.key.clone(), (id, chunk.manifest.len() as u64));
        keys.push(chunk.key.clone());
        ids.push(id.to_hex());
        counts.push(count(chunk.manifest.len())?);
        payloads.push(bytes);
    }
    let root = chunked_manifest_root(&metas.values().map(|(id, _)| *id).collect::<Vec<_>>());
    let total = metas.values().map(|(_, entries)| *entries).sum::<u64>();
    upsert_manifest_row(tx, repo_id, zone, root, None, total, now).await?;
    let kept = keys.iter().cloned().collect::<BTreeSet<_>>();
    let dropped = replaced
        .iter()
        .filter(|key| !kept.contains(*key))
        .cloned()
        .collect::<Vec<_>>();
    if !dropped.is_empty() {
        tx.execute_raw(statement(
            "DELETE FROM scope_vcs_manifest_chunks
             WHERE repo_id = $1 AND zone_id = $2 AND chunk_key = ANY($3::text[])",
            vec![repo_id.into(), zone.as_str().into(), dropped.into()],
        ))
        .await?;
    }
    tx.execute_raw(statement(
        "INSERT INTO scope_vcs_manifest_chunks (
            repo_id, zone_id, chunk_key, chunk_id, entry_count, chunk_bytes, updated_at_unix
         )
         SELECT $1, $2, c.chunk_key, c.chunk_id, c.entry_count, c.chunk_bytes, $7
         FROM unnest($3::text[], $4::text[], $5::bigint[], $6::bytea[])
              AS c(chunk_key, chunk_id, entry_count, chunk_bytes)
         ON CONFLICT (repo_id, zone_id, chunk_key) DO UPDATE SET
            chunk_id = EXCLUDED.chunk_id, entry_count = EXCLUDED.entry_count,
            chunk_bytes = EXCLUDED.chunk_bytes, updated_at_unix = EXCLUDED.updated_at_unix",
        vec![
            repo_id.into(),
            zone.as_str().into(),
            keys.into(),
            ids.into(),
            counts.into(),
            payloads.into(),
            now.into(),
        ],
    ))
    .await?;
    Ok(())
}
