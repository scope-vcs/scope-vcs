use super::rows::NativeRowExt;
use super::rows::{NativeSlabRecord, zone};
use super::{
    NativePendingSlab,
    archive::{self, NativeArchiveLocation, NativeHistoryCoverage},
};
use crate::db::sql::{PgConnExt, RowExt};
use crate::db::{NativeVcsStore, begin_metadata_read_snapshot};
use anyhow::{Context, Result};
use scope_domain::views::ZoneId;
use sea_orm::{ConnectionTrait, DatabaseTransaction, QueryResult, Value};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod references;

#[derive(Default, Debug, Serialize)]
pub struct Findings {
    pub count: u64,
    pub examples: Vec<String>,
}

impl Findings {
    pub fn record(&mut self, description: String) {
        self.count += 1;
        if self.examples.len() < 100 {
            self.examples.push(description);
        }
    }
}

#[derive(Debug, Default, Serialize)]
pub struct ZoneInventory {
    pub head: i64,
    pub coverage: Option<NativeHistoryCoverage>,
    pub last_change_id: Option<String>,
    pub history_floor: i64,
    pub earliest_delta: Option<i64>,
    pub earliest_replayable_delta: Option<i64>,
    pub gaps: Vec<(i64, i64)>,
    pub path_versions: u64,
    pub manifest_id: Option<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub repo_id: String,
    pub incarnation_id: String,
    pub database_bytes: i64,
    pub zones: BTreeMap<String, ZoneInventory>,
    pub request_pins: u64,
    pub invalidated_request_heads: u64,
    pub pending_by_key: BTreeMap<u32, u64>,
    pub pending_without_object: u64,
    pub open_request_heads: u64,
    pub inline_bytes: u64,
    pub slab_bytes: u64,
    pub logical_bytes: u64,
    pub inline_by_key: BTreeMap<u32, u64>,
    pub archives_by_key: BTreeMap<u32, u64>,
    pub retired_bytes: u64,
    pub retired_by_key: BTreeMap<u32, u64>,
    pub previous_incarnation_slabs_by_key: BTreeMap<u32, u64>,
    pub slabs_by_key: BTreeMap<u32, u64>,
    pub missing: Findings,
    pub corrupt: Findings,
    pub unavailable: Findings,
    pub unreferenced: Findings,
}

impl Report {
    pub fn verified(&self) -> bool {
        self.missing.count == 0 && self.corrupt.count == 0 && self.unavailable.count == 0
    }
}

struct Cursor {
    name: Option<&'static str>,
    fetch: String,
    pending: std::vec::IntoIter<QueryResult>,
}

impl Cursor {
    async fn open(
        tx: &DatabaseTransaction,
        name: &'static str,
        batch: usize,
        sql: &str,
        values: Vec<Value>,
    ) -> Result<Self> {
        tx.pg_exec(
            &format!("DECLARE {name} NO SCROLL CURSOR FOR {sql}"),
            values,
        )
        .await?;
        Ok(Self {
            name: Some(name),
            fetch: format!("FETCH FORWARD {batch} FROM {name}"),
            pending: Default::default(),
        })
    }

    async fn next(&mut self, tx: &DatabaseTransaction) -> Result<Option<QueryResult>> {
        if self.name.is_none() {
            return Ok(None);
        }
        if self.pending.len() == 0 {
            self.pending = tx.pg_all(&self.fetch, vec![]).await?.into_iter();
        }
        let next = self.pending.next();
        if next.is_none() {
            self.close(tx).await?;
        }
        Ok(next)
    }

    async fn close(&mut self, tx: &DatabaseTransaction) -> Result<()> {
        if let Some(name) = self.name.take() {
            tx.execute_unprepared(&format!("CLOSE {name}")).await?;
        }
        Ok(())
    }
}

pub struct Snapshot {
    tx: DatabaseTransaction,
    inline: Cursor,
    slabs: Cursor,
    pending: Cursor,
    archives: Cursor,
}

pub struct Inline {
    pub zone: ZoneId,
    pub id: String,
    pub size: i64,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Deserialize)]
pub struct SlabMember {
    pub size: u64,
    pub frame_index: Option<i32>,
    pub frame_offset: Option<i32>,
}

pub struct Slab {
    pub record: NativeSlabRecord,
    pub key_version: u32,
    pub wrapped_key: Option<Vec<u8>>,
    pub frame_table: Option<Vec<u8>>,
    pub members: BTreeMap<String, SlabMember>,
    pub retired: bool,
}

impl NativeVcsStore {
    pub async fn integrity_snapshot(&self, repo_id: &str) -> Result<(Snapshot, Report)> {
        let tx = begin_metadata_read_snapshot(&self.db).await?;
        let row = tx
            .pg_one(
                "SELECT incarnation_id, repo_config, pg_database_size(current_database()) AS database_bytes
             FROM scope_repositories WHERE id = $1",
                vec![repo_id.into()],
            )
            .await?
            .context("repository not found")?;
        let mut report = Report {
            repo_id: repo_id.into(),
            incarnation_id: row.col("incarnation_id")?,
            database_bytes: row.col("database_bytes")?,
            ..Default::default()
        };
        let config = serde_json::from_value(row.col("repo_config")?)?;
        references::check(&tx, &mut report, &config).await?;
        for prior in tx.pg_all(
            "SELECT key_version, count(*) AS copies FROM (
                SELECT key_version FROM scope_vcs_slabs WHERE repo_id = $1 AND incarnation_id <> $2
                UNION ALL
                SELECT key_version FROM scope_vcs_retired_slabs WHERE repo_id = $1 AND incarnation_id <> $2
             ) previous GROUP BY key_version",
            vec![repo_id.into(), report.incarnation_id.as_str().into()],
        ).await? {
            let version: i16 = prior.col("key_version")?;
            let copies: i64 = prior.col("copies")?;
            report.previous_incarnation_slabs_by_key.insert(version.try_into()?, copies.try_into()?);
        }
        let inline = Cursor::open(
            &tx,
            "inline_blobs",
            64,
            "SELECT zone_id, object_id, size_bytes, inline_bytes FROM scope_vcs_objects
             WHERE repo_id = $1 AND storage_kind = 'inline' ORDER BY zone_id, object_id",
            vec![repo_id.into()],
        )
        .await?;
        let slabs = Cursor::open(
            &tx,
            "slabs",
            1,
            "SELECT s.*, COALESCE((
               SELECT jsonb_object_agg(
                 o.object_id,
                 jsonb_build_object(
                   'size', o.size_bytes,
                   'frame_index', CASE WHEN s.retired THEN NULL ELSE o.slab_frame_index END,
                   'frame_offset', CASE WHEN s.retired THEN NULL ELSE o.slab_frame_offset END
                 )
               )
               FROM scope_vcs_objects o WHERE o.repo_id = s.repo_id AND o.zone_id = s.zone_id
                 AND (CASE WHEN s.retired THEN o.object_id = ANY(s.object_ids) ELSE o.slab_id = s.slab_id END)
             ), '{}'::jsonb) AS members FROM (
                SELECT repo_id, incarnation_id, zone_id, slab_id, object_key, key_version,
                       min_seq, max_seq, compressed_bytes, wrapped_key, frame_table,
                       false AS retired, NULL::text[] AS object_ids
                FROM scope_vcs_slabs WHERE repo_id = $1
                UNION ALL
                SELECT repo_id, incarnation_id, zone_id, slab_id, object_key, key_version,
                       min_seq, max_seq, compressed_bytes, NULL::bytea, NULL::bytea,
                       true, object_ids
                FROM scope_vcs_retired_slabs WHERE repo_id = $1
             ) s WHERE s.incarnation_id = $2 ORDER BY s.zone_id, s.slab_id",
            vec![repo_id.into(),report.incarnation_id.as_str().into()],
        )
        .await?;
        let archives = Cursor::open(
            &tx,
            "archives",
            16,
            "SELECT * FROM scope_vcs_history_segments WHERE repo_id=$1 ORDER BY zone_id,first_seq",
            vec![repo_id.into()],
        )
        .await?;
        let pending = Cursor::open(
            &tx,
            "pending_uploads",
            64,
            "SELECT repo_id, incarnation_id, zone_id, slab_id, object_key
             FROM scope_vcs_pending_slabs WHERE repo_id = $1 AND incarnation_id = $2 AND NOT reclaiming",
            vec![repo_id.into(),report.incarnation_id.as_str().into()],
        )
        .await?;
        Ok((
            Snapshot {
                tx,
                inline,
                slabs,
                pending,
                archives,
            },
            report,
        ))
    }
}

impl Snapshot {
    pub async fn next_inline(&mut self) -> Result<Option<Inline>> {
        let Some(row) = self.inline.next(&self.tx).await? else {
            return Ok(None);
        };
        Ok(Some(Inline {
            zone: row.zone("zone_id")?,
            id: row.col("object_id")?,
            size: row.col("size_bytes")?,
            bytes: row.col("inline_bytes")?,
        }))
    }

    pub async fn next_slab(&mut self) -> Result<Option<Slab>> {
        let Some(row) = self.slabs.next(&self.tx).await? else {
            return Ok(None);
        };
        Ok(Some(Slab {
            record: NativeSlabRecord::from_row(&row)?,
            key_version: u32::try_from(row.col::<i16>("key_version")?)?,
            wrapped_key: row.col("wrapped_key")?,
            frame_table: row.col("frame_table")?,
            retired: row.col("retired")?,
            members: serde_json::from_value(row.col("members")?)?,
        }))
    }

    pub async fn next_archive(&mut self) -> Result<Option<NativeArchiveLocation>> {
        self.archives
            .next(&self.tx)
            .await?
            .map(NativeArchiveLocation::from_row)
            .transpose()
            .map_err(Into::into)
    }

    pub async fn archive_matches(
        &self,
        location: &NativeArchiveLocation,
        raw: &[u8],
    ) -> Result<bool> {
        let segment = archive::segment(
            &self.tx,
            &location.repo_id,
            &location.zone,
            location.first_seq - 1,
            location.last_seq,
        )
        .await?;
        Ok(segment.incarnation_id == location.incarnation_id && segment.encode()? == raw)
    }

    pub async fn next_pending(&mut self) -> Result<Option<NativePendingSlab>> {
        let Some(row) = self.pending.next(&self.tx).await? else {
            return Ok(None);
        };
        Ok(Some(NativePendingSlab {
            repo_id: row.col("repo_id")?,
            incarnation_id: row.col("incarnation_id")?,
            zone: row.zone("zone_id")?,
            slab_id: row.col("slab_id")?,
            object_key: row.col("object_key")?,
        }))
    }

    pub async fn finish(self) -> Result<()> {
        self.tx.commit().await?;
        Ok(())
    }
}
