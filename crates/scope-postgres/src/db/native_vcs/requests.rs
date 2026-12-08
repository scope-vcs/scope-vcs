use super::{
    commit::{
        NativeObjectWrite, NativeSlabWrite, fence_repository, lock_repository, write_slab_rows,
    },
    object_rows::{require_zone_objects, upserted_objects, write_objects},
    rows::{object_id, seq, zone, zone_ids},
};
use crate::{
    db::{
        NativeVcsStore,
        integer_columns::{i64_to_u64, u64_to_i64},
        json::{decode_json, encode_json},
        request_diff_stats::insert_diff_stat,
    },
    error::PostgresError,
};
use scope_domain::{
    repo_config::RepoConfig,
    requests::{RequestRevision, RequestViewMains, RevisionDiffStat},
    views::{ViewId, Views, ZoneId},
};
use scope_vcs::{DeltaOp, native_main_oid};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction, Statement, Value};
use std::collections::BTreeMap;

pub type NativeZoneOps = BTreeMap<ZoneId, Vec<DeltaOp>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeRequestRevision {
    pub revision_id: String,
    pub request_id: String,
    pub head_oid: String,
    pub base_zone_seqs: BTreeMap<ZoneId, u64>,
    pub zone_ops: NativeZoneOps,
    pub message: String,
    pub created_at_unix: u64,
}

#[derive(Clone, Debug)]
pub struct NativeRequestUpload {
    pub incarnation_id: String,
    pub repo_config: RepoConfig,
    pub base_zone_seqs: BTreeMap<ZoneId, u64>,
    pub zone_ops: NativeZoneOps,
    pub message: String,
    pub slabs: Vec<NativeSlabWrite>,
    pub objects: Vec<NativeObjectWrite>,
    pub diff_stat: RevisionDiffStat,
}

fn statement(sql: &str, values: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

const REVISION_COLUMNS: &str = "revision_id, request_id, head_oid, base_zone_seqs_json, ops_json, \
     message, created_at_unix";

fn revision_row(row: &sea_orm::QueryResult) -> Result<NativeRequestRevision, PostgresError> {
    Ok(NativeRequestRevision {
        revision_id: row.try_get("", "revision_id")?,
        request_id: row.try_get("", "request_id")?,
        head_oid: row.try_get("", "head_oid")?,
        base_zone_seqs: decode_json(row.try_get("", "base_zone_seqs_json")?)?,
        zone_ops: decode_json(row.try_get("", "ops_json")?)?,
        message: row.try_get("", "message")?,
        created_at_unix: i64_to_u64(row.try_get("", "created_at_unix")?, "revision time")?,
    })
}

pub(in crate::db) async fn main_oid<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    zones: Option<&[ZoneId]>,
) -> Result<Option<String>, PostgresError> {
    let rows = conn
        .query_all_raw(statement(
            "SELECT repo.incarnation_id, frontier.zone_id, frontier.head_seq, manifest.manifest_id
             FROM scope_repositories repo
             JOIN scope_vcs_zone_frontiers frontier ON frontier.repo_id = repo.id
             LEFT JOIN scope_vcs_zone_manifests manifest
               ON manifest.repo_id = frontier.repo_id AND manifest.zone_id = frontier.zone_id
             WHERE repo.id = $1
               AND ($2::text[] IS NULL OR frontier.zone_id = ANY($2::text[]))",
            vec![repo_id.into(), zones.map(zone_ids).into()],
        ))
        .await?;
    let mut incarnation = String::new();
    let mut frontiers = Vec::with_capacity(rows.len());
    for row in rows {
        incarnation = row.try_get("", "incarnation_id")?;
        frontiers.push((
            zone(row.try_get("", "zone_id")?)?,
            seq(row.try_get("", "head_seq")?)?,
            row.try_get::<Option<String>>("", "manifest_id")?
                .map(|raw| object_id(&raw))
                .transpose()?,
        ));
    }
    Ok(native_main_oid(
        &incarnation,
        frontiers
            .iter()
            .map(|(zone, head, manifest)| (zone, *head, manifest.as_ref())),
    ))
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
    let mut mains = Vec::new();
    for definition in views.iter().filter(|view| !views.is_full(&view.id)) {
        if let Some(oid) = view_main_oid(conn, repo_id, views, &definition.id).await? {
            mains.push((definition.id.clone(), oid));
        }
    }
    Ok(RequestViewMains::new(views, mains))
}

pub(in crate::db) async fn is_native<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<bool, PostgresError> {
    Ok(conn
        .query_one_raw(statement(
            "SELECT 1 AS native FROM scope_repositories WHERE id = $1 AND vcs_backend = 'native'",
            vec![repo_id.into()],
        ))
        .await?
        .is_some())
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
    let zones = || {
        upload
            .zone_ops
            .iter()
            .map(|(zone, ops)| (zone, ops.as_slice()))
    };
    require_zone_objects(tx, repo_id, zones()).await?;
    tx.execute_raw(statement(
        "INSERT INTO scope_vcs_request_revisions (
            revision_id, repo_id, request_id, head_oid, base_zone_seqs_json, ops_json, message,
            created_at_unix
         ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        vec![
            revision.id.as_str().into(),
            repo_id.into(),
            revision.request_id.as_str().into(),
            revision.new_head_oid.as_str().into(),
            encode_json(&upload.base_zone_seqs)?.into(),
            encode_json(&upload.zone_ops)?.into(),
            upload.message.as_str().into(),
            u64_to_i64(revision.created_at_unix, "revision time")?.into(),
        ],
    ))
    .await?;
    let (object_zones, object_ids) = upserted_objects(zones());
    tx.execute_raw(statement(
        "INSERT INTO scope_vcs_request_objects (revision_id, repo_id, zone_id, object_id)
         SELECT $1, $2, wanted.zone_id, wanted.object_id
         FROM unnest($3::text[], $4::text[]) AS wanted(zone_id, object_id)",
        vec![
            revision.id.as_str().into(),
            repo_id.into(),
            object_zones.into(),
            object_ids.into(),
        ],
    ))
    .await?;
    insert_diff_stat(tx, &revision.id, &upload.diff_stat).await?;
    Ok(())
}

pub(in crate::db) async fn latest_request_revision<C: ConnectionTrait>(
    conn: &C,
    request_id: &str,
) -> Result<Option<NativeRequestRevision>, PostgresError> {
    conn.query_one_raw(statement(
        &format!(
            "SELECT {REVISION_COLUMNS} FROM scope_vcs_request_revisions
             WHERE request_id = $1
               AND head_oid = (SELECT head_oid FROM scope_requests WHERE id = $1)
             ORDER BY created_at_unix DESC, revision_id DESC LIMIT 1"
        ),
        vec![request_id.into()],
    ))
    .await?
    .as_ref()
    .map(revision_row)
    .transpose()
}

impl NativeVcsStore {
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
            .query_one_raw(statement(
                &format!(
                    "SELECT {REVISION_COLUMNS} FROM scope_vcs_request_revisions
                     WHERE request_id = $1 AND {column} = $2
                     ORDER BY created_at_unix DESC, revision_id DESC LIMIT 1"
                ),
                vec![request_id.into(), value.into()],
            ))
            .await?
            .as_ref()
            .map(revision_row)
            .transpose()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_latest_request_revision"))]
    pub async fn latest_request_revision(
        &self,
        request_id: &str,
    ) -> Result<Option<NativeRequestRevision>, PostgresError> {
        latest_request_revision(self.db.as_ref(), request_id).await
    }
}
