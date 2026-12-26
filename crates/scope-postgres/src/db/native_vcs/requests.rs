use super::rows::NativeRowExt;
use super::{
    commit::{
        NativeObjectWrite, NativeSlabWrite, fence_repository, lock_repository, write_slab_rows,
    },
    object_rows::{require_zone_objects, upserted_objects, write_objects},
    rows::{object_id, seq, zone, zone_ids},
};
use crate::db::{sql::IntColExt, sql::PgConnExt, sql::RowExt};
use crate::{
    db::{
        NativeVcsStore,
        request_diff_stats::insert_diff_stat,
        sql::{decode_json, encode_json},
    },
    error::PostgresError,
};
use scope_domain::{
    policy::ScopePath,
    repo_config::RepoConfig,
    requests::{RequestRevision, RequestViewMains, RevisionDiffStat},
    views::{ViewId, Views, ZoneId},
};
use scope_vcs::{DeltaOp, ObjectId, authorize_op, native_main_oid};
use sea_orm::{ConnectionTrait, DatabaseTransaction};
use std::collections::BTreeMap;

pub type NativeZoneOps = BTreeMap<ZoneId, Vec<DeltaOp>>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeRevisionPage {
    pub covered: usize,
    pub revisions: BTreeMap<String, NativeRequestRevision>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeRequestRevision {
    pub revision_id: String,
    pub request_id: String,
    pub head_oid: String,
    pub base_zone_seqs: BTreeMap<ZoneId, u64>,
    pub base_ops: NativeZoneOps,
    pub zone_ops: NativeZoneOps,
    pub message: String,
    pub created_at_unix: u64,
}

#[derive(Clone, Debug)]
pub struct NativeRequestUpload {
    pub incarnation_id: String,
    pub repo_config: RepoConfig,
    pub base_zone_seqs: BTreeMap<ZoneId, u64>,
    pub base_ops: NativeZoneOps,
    pub zone_ops: NativeZoneOps,
    pub message: String,
    pub slabs: Vec<NativeSlabWrite>,
    pub objects: Vec<NativeObjectWrite>,
    pub diff_stat: RevisionDiffStat,
}

const REVISION_COLUMNS: &str = "revision_id, request_id, head_oid, base_zone_seqs_json, \
     base_ops_json, ops_json, message, created_at_unix";

pub fn compose_ops(layers: &[&NativeZoneOps]) -> NativeZoneOps {
    let mut tree = BTreeMap::<ZoneId, BTreeMap<ScopePath, DeltaOp>>::new();
    for (zone, ops) in layers.iter().flat_map(|layer| layer.iter()) {
        let paths = tree.entry(zone.clone()).or_default();
        for op in ops {
            paths.insert(op.path().clone(), op.clone());
        }
    }
    tree.into_iter()
        .map(|(zone, ops)| (zone, ops.into_values().collect()))
        .collect()
}

pub(in crate::db) async fn lineage_contains<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
    pinned_revision_id: &str,
) -> Result<bool, PostgresError> {
    let rows = conn
        .pg_all(
            "SELECT id, rewrote_history FROM scope_request_revisions
             WHERE request_id = $1 ORDER BY position DESC, id DESC",
            vec![request_id.into()],
        )
        .await?;
    for row in rows {
        if row.col::<String>("id")? == pinned_revision_id {
            return Ok(true);
        }
        if row.col::<bool>("rewrote_history")? {
            return Ok(false);
        }
    }
    Ok(false)
}

fn layered<'a>(
    base_ops: &'a NativeZoneOps,
    zone_ops: &'a NativeZoneOps,
) -> impl Iterator<Item = (&'a ZoneId, &'a [DeltaOp])> + Clone {
    [base_ops, zone_ops]
        .into_iter()
        .flatten()
        .map(|(zone, ops)| (zone, ops.as_slice()))
}

impl NativeRequestRevision {
    pub fn tree_ops(&self) -> NativeZoneOps {
        compose_ops(&[&self.base_ops, &self.zone_ops])
    }

    pub fn authorized(&self, config: &RepoConfig, view: &ViewId) -> bool {
        layered(&self.base_ops, &self.zone_ops).all(|(zone, ops)| {
            ops.iter()
                .all(|op| authorize_op(config, view, op).is_ok_and(|label| label == *zone))
        })
    }
}

fn revision_row(row: &sea_orm::QueryResult) -> Result<NativeRequestRevision, PostgresError> {
    Ok(NativeRequestRevision {
        revision_id: row.col("revision_id")?,
        request_id: row.col("request_id")?,
        head_oid: row.col("head_oid")?,
        base_zone_seqs: row.json("base_zone_seqs_json")?,
        base_ops: row.json("base_ops_json")?,
        zone_ops: row.json("ops_json")?,
        message: row.col("message")?,
        created_at_unix: row.u64("created_at_unix", "revision time")?,
    })
}

pub(in crate::db) type Frontier = (ZoneId, u64, Option<ObjectId>);

pub(super) async fn frontiers<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    zones: Option<&[ZoneId]>,
) -> Result<(String, Vec<Frontier>), PostgresError> {
    let rows = conn
        .pg_all(
            "SELECT repo.incarnation_id, frontier.zone_id, frontier.head_seq, manifest.manifest_id
             FROM scope_repositories repo
             JOIN scope_vcs_zone_frontiers frontier ON frontier.repo_id = repo.id
             LEFT JOIN scope_vcs_zone_manifests manifest
               ON manifest.repo_id = frontier.repo_id AND manifest.zone_id = frontier.zone_id
             WHERE repo.id = $1
               AND ($2::text[] IS NULL OR frontier.zone_id = ANY($2::text[]))",
            vec![repo_id.into(), zones.map(zone_ids).into()],
        )
        .await?;
    let mut incarnation = String::new();
    let mut frontiers = Vec::with_capacity(rows.len());
    for row in rows {
        incarnation = row.col("incarnation_id")?;
        frontiers.push((
            row.zone("zone_id")?,
            row.seq("head_seq")?,
            row.col::<Option<String>>("manifest_id")?
                .map(|raw| object_id(&raw))
                .transpose()?,
        ));
    }
    Ok((incarnation, frontiers))
}

pub(in crate::db) fn frontier_oid<'a>(
    incarnation: &str,
    frontiers: impl IntoIterator<Item = &'a Frontier>,
) -> Option<String> {
    native_main_oid(
        incarnation,
        frontiers
            .into_iter()
            .map(|(zone, head, manifest)| (zone, *head, manifest.as_ref())),
    )
}

pub(in crate::db) async fn main_oid<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    zones: Option<&[ZoneId]>,
) -> Result<Option<String>, PostgresError> {
    let (incarnation, frontiers) = frontiers(conn, repo_id, zones).await?;
    Ok(frontier_oid(&incarnation, &frontiers))
}

pub(in crate::db) async fn view_main_oid<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    views: &Views,
    view: &ViewId,
) -> Result<Option<String>, PostgresError> {
    let zones = views.view_zones(view).into_iter().collect::<Vec<_>>();
    main_oid(conn, repo_id, Some(&zones)).await
}

pub(in crate::db) async fn view_mains<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    views: &Views,
) -> Result<RequestViewMains, PostgresError> {
    let (incarnation, frontiers) = frontiers(conn, repo_id, None).await?;
    Ok(mains_from_frontiers(&incarnation, &frontiers, views, None).1)
}

pub(in crate::db) const REPOSITORY_FRONTIERS_JSON: &str = "(SELECT coalesce(jsonb_agg(
        jsonb_build_array(frontier.zone_id, frontier.head_seq, manifest.manifest_id)), '[]'::jsonb)
    FROM scope_vcs_zone_frontiers frontier
    LEFT JOIN scope_vcs_zone_manifests manifest
      ON manifest.repo_id = frontier.repo_id AND manifest.zone_id = frontier.zone_id
    WHERE frontier.repo_id = repo.id)";

pub(in crate::db) fn frontiers_from_json(
    value: serde_json::Value,
) -> Result<Vec<Frontier>, PostgresError> {
    decode_json::<Vec<(String, i64, Option<String>)>>(value)?
        .into_iter()
        .map(|(zone_id, head_seq, manifest_id)| {
            Ok((
                zone(zone_id)?,
                seq(head_seq)?,
                manifest_id.map(|raw| object_id(&raw)).transpose()?,
            ))
        })
        .collect()
}

pub(in crate::db) fn mains_from_frontiers(
    incarnation: &str,
    frontiers: &[Frontier],
    views: &Views,
    reader_view: Option<&ViewId>,
) -> (Option<String>, RequestViewMains) {
    let view_oid = |view: &ViewId| {
        let zones = views.view_zones(view);
        frontier_oid(
            incarnation,
            frontiers.iter().filter(|(zone, ..)| zones.contains(zone)),
        )
    };
    let mains = views
        .iter()
        .filter(|view| !views.is_full(&view.id))
        .filter_map(|view| Some((view.id.clone(), view_oid(&view.id)?)))
        .collect::<Vec<_>>();
    (
        reader_view.and_then(view_oid),
        RequestViewMains::new(views, mains),
    )
}

pub(in crate::db) async fn record_request_revision(
    tx: &DatabaseTransaction,
    repo_id: &str,
    revision: &RequestRevision,
    upload: &NativeRequestUpload,
) -> Result<(), PostgresError> {
    lock_repository(tx, repo_id).await?;
    fence_repository(
        tx,
        repo_id,
        &upload.incarnation_id,
        Some(&upload.repo_config),
    )
    .await?;
    write_slab_rows(
        tx,
        (repo_id, &upload.incarnation_id),
        &upload.slabs,
        &BTreeMap::new(),
    )
    .await?;
    write_objects(tx, repo_id, &upload.objects).await?;
    let zones = layered(&upload.base_ops, &upload.zone_ops);
    require_zone_objects(tx, repo_id, zones.clone()).await?;
    tx.pg_exec(
        "INSERT INTO scope_vcs_request_revisions (
            revision_id, repo_id, request_id, head_oid, base_zone_seqs_json, ops_json, message,
            created_at_unix, base_ops_json
         ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        vec![
            revision.id.as_str().into(),
            repo_id.into(),
            revision.request_id.as_str().into(),
            revision.new_head_oid.as_str().into(),
            encode_json(&upload.base_zone_seqs)?.into(),
            encode_json(&upload.zone_ops)?.into(),
            upload.message.as_str().into(),
            revision.created_at_unix.to_i64("revision time")?.into(),
            encode_json(&upload.base_ops)?.into(),
        ],
    )
    .await?;
    let (object_zones, object_ids) = upserted_objects(zones);
    tx.pg_exec(
        "INSERT INTO scope_vcs_request_objects (revision_id, repo_id, zone_id, object_id)
         SELECT $1, $2, wanted.zone_id, wanted.object_id
         FROM unnest($3::text[], $4::text[]) AS wanted(zone_id, object_id)",
        vec![
            revision.id.as_str().into(),
            repo_id.into(),
            object_zones.into(),
            object_ids.into(),
        ],
    )
    .await?;
    insert_diff_stat(tx, &revision.id, &upload.diff_stat).await?;
    Ok(())
}

pub(in crate::db) async fn latest_request_revision<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
) -> Result<Option<NativeRequestRevision>, PostgresError> {
    conn.pg_one(
        &format!(
            "SELECT {REVISION_COLUMNS} FROM scope_vcs_request_revisions
             WHERE request_id = $1
               AND head_oid = (SELECT head_oid FROM scope_requests WHERE id = $1)
             ORDER BY created_at_unix DESC, revision_id DESC LIMIT 1"
        ),
        vec![request_id.into()],
    )
    .await?
    .as_ref()
    .map(revision_row)
    .transpose()
}

async fn stored_revision_objects<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    (config, view): (&RepoConfig, &ViewId),
    revision: &NativeRequestRevision,
    pin: bool,
) -> Result<bool, PostgresError> {
    if !revision.authorized(config, view) {
        return Ok(false);
    }
    let (zones, ids) = upserted_objects(layered(&revision.base_ops, &revision.zone_ops));
    if ids.is_empty() {
        return Ok(true);
    }
    let wanted = ids.len();
    let present = conn
        .pg_one(
            "WITH present AS (
               SELECT object.zone_id, object.object_id
               FROM unnest($3::text[], $4::text[]) AS wanted(zone_id, object_id)
               JOIN scope_vcs_objects object
                 ON object.repo_id = $2 AND object.zone_id = wanted.zone_id
                AND object.object_id = wanted.object_id
             ),
             pinned AS (
               INSERT INTO scope_vcs_request_objects (revision_id, repo_id, zone_id, object_id)
               SELECT $1, $2, zone_id, object_id FROM present WHERE $5
               ON CONFLICT DO NOTHING
             )
             SELECT count(*) AS present FROM present",
            vec![
                revision.revision_id.as_str().into(),
                repo_id.into(),
                zones.into(),
                ids.into(),
                pin.into(),
            ],
        )
        .await?
        .ok_or_else(|| PostgresError::internal_message("object count returned no row"))?
        .col::<i64>("present")?;
    Ok(usize::try_from(present).is_ok_and(|present| present == wanted))
}

pub(in crate::db) async fn repin_request_head(
    tx: &DatabaseTransaction,
    repo_id: &str,
    (request_id, view): (&str, &ViewId),
) -> Result<bool, PostgresError> {
    lock_repository(tx, repo_id).await?;
    let Some(revision) = latest_request_revision(tx, request_id).await? else {
        return Ok(true);
    };
    let config: RepoConfig = decode_json(
        tx.pg_one(
            "SELECT repo_config FROM scope_repositories WHERE id = $1",
            vec![repo_id.into()],
        )
        .await?
        .ok_or_else(|| PostgresError::not_found("repository not found"))?
        .col("repo_config")?,
    )?;
    stored_revision_objects(tx, repo_id, (&config, view), &revision, true).await
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_request_revision_stored"))]
    pub async fn request_revision_stored(
        &self,
        repo_id: &str,
        authorized: (&RepoConfig, &ViewId),
        revision: &NativeRequestRevision,
    ) -> Result<bool, PostgresError> {
        stored_revision_objects(self.db.as_ref(), repo_id, authorized, revision, false).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_main_oid"))]
    pub async fn main_oid(
        &self,
        repo_id: &str,
        zones: &[ZoneId],
    ) -> Result<Option<String>, PostgresError> {
        main_oid(self.db.as_ref(), repo_id, Some(zones)).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_request_revision"))]
    pub async fn request_revision(
        &self,
        request_id: &str,
        revision_id: &str,
    ) -> Result<Option<NativeRequestRevision>, PostgresError> {
        self.request_revision_where("revision_id", request_id, revision_id)
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_request_revision_page"))]
    pub async fn request_revision_page(
        &self,
        request_id: &str,
        revision_ids: &[String],
        max_bytes: i64,
    ) -> Result<NativeRevisionPage, PostgresError> {
        if revision_ids.is_empty() {
            return Ok(NativeRevisionPage::default());
        }
        let rows = self
            .db
            .pg_all(
                &format!(
                    "SELECT {REVISION_COLUMNS}, place, stored FROM (
                       SELECT {REVISION_COLUMNS}, wanted.place, count(*) OVER () AS stored,
                              sum(octet_length(base_ops_json::text) + octet_length(ops_json::text)
                                  + octet_length(message))
                                OVER (ORDER BY wanted.place
                                      ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING) AS earlier
                       FROM unnest($2::text[]) WITH ORDINALITY AS wanted(id, place)
                       JOIN scope_vcs_request_revisions ON revision_id = wanted.id
                       WHERE request_id = $1
                     ) AS revision
                     WHERE COALESCE(earlier, 0) < $3
                     ORDER BY place"
                ),
                vec![
                    request_id.into(),
                    revision_ids.to_vec().into(),
                    max_bytes.into(),
                ],
            )
            .await?;
        let covered = match rows.last() {
            Some(last) if rows.len() < last.u64("stored", "stored revisions")? as usize => {
                last.u64("place", "revision place")? as usize
            }
            _ => revision_ids.len(),
        };
        let revisions = rows
            .iter()
            .map(|row| revision_row(row).map(|revision| (revision.revision_id.clone(), revision)))
            .collect::<Result<_, _>>()?;
        Ok(NativeRevisionPage { covered, revisions })
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_request_revision_at_head"))]
    pub async fn request_revision_at_head(
        &self,
        request_id: &str,
        head_oid: &str,
    ) -> Result<Option<NativeRequestRevision>, PostgresError> {
        self.request_revision_where("head_oid", request_id, head_oid)
            .await
    }

    async fn request_revision_where(
        &self,
        column: &str,
        request_id: &str,
        value: &str,
    ) -> Result<Option<NativeRequestRevision>, PostgresError> {
        self.db
            .pg_one(
                &format!(
                    "SELECT {REVISION_COLUMNS} FROM scope_vcs_request_revisions
                     WHERE request_id = $1 AND {column} = $2
                     ORDER BY created_at_unix DESC, revision_id DESC LIMIT 1"
                ),
                vec![request_id.into(), value.into()],
            )
            .await?
            .as_ref()
            .map(revision_row)
            .transpose()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_request_lineage_contains"))]
    pub async fn request_lineage_contains(
        &self,
        request_id: &str,
        pinned_revision_id: &str,
    ) -> Result<bool, PostgresError> {
        lineage_contains(self.db.as_ref(), request_id, pinned_revision_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_latest_request_revision"))]
    pub async fn latest_request_revision(
        &self,
        request_id: &str,
    ) -> Result<Option<NativeRequestRevision>, PostgresError> {
        latest_request_revision(self.db.as_ref(), request_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_latest_request_revisions"))]
    pub async fn latest_request_revisions(
        &self,
        request_ids: &[String],
    ) -> Result<BTreeMap<String, NativeRequestRevision>, PostgresError> {
        if request_ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        self.db
            .pg_all(&format!(
                    "SELECT DISTINCT ON (request_id) {REVISION_COLUMNS} FROM scope_vcs_request_revisions
                     WHERE request_id = ANY($1::text[])
                       AND (request_id, head_oid) IN (
                         SELECT id, head_oid FROM scope_requests WHERE id = ANY($1::text[])
                       )
                     ORDER BY request_id, created_at_unix DESC, revision_id DESC"
                ), vec![request_ids.to_vec().into()])
            .await?
            .iter()
            .map(|row| revision_row(row).map(|revision| (revision.request_id.clone(), revision)))
            .collect()
    }
}
