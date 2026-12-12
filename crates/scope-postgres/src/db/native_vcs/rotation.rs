use super::{
    commit::fence_repository,
    rows::{object_id, zone},
};
use crate::db::{integer_columns::IntColExt, sql::PgConnExt, sql::RowExt};
use crate::{db::NativeVcsStore, error::PostgresError};
use scope_domain::views::ZoneId;
use scope_vcs::{Incarnation, ObjectId};

#[derive(Clone, Default)]
pub struct NativeRotationCursor {
    repo_id: String,
    zone_id: String,
    object_id: String,
}

pub struct NativeInlineCandidate {
    pub repo_id: String,
    pub incarnation_id: String,
    pub zone: ZoneId,
    pub object_id: ObjectId,
    pub size_bytes: u64,
    pub sealed: Vec<u8>,
}

pub struct NativeInlineReplacement {
    pub zone: ZoneId,
    pub object_id: ObjectId,
    pub original: Vec<u8>,
    pub replacement: Vec<u8>,
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_inline_rotation_page"))]
    pub async fn inline_rotation_page(
        &self,
        after: &NativeRotationCursor,
        repos: Vec<String>,
        active_version: u32,
        max_rows: u64,
        max_bytes: u64,
    ) -> Result<(NativeRotationCursor, Vec<NativeInlineCandidate>), PostgresError> {
        let rows = self
            .db
            .pg_all(
                "WITH page AS (
                SELECT repo_id, zone_id, object_id, size_bytes, inline_bytes
                FROM scope_vcs_objects
                WHERE storage_kind = 'inline' AND repo_id=ANY($7::text[]) AND (repo_id, zone_id, object_id) > ($1, $2, $3)
                  AND substring(inline_bytes FROM 2 FOR 4) <> $6
                ORDER BY repo_id, zone_id, object_id LIMIT $4
             ), sized AS (
                SELECT *, sum(coalesce(octet_length(inline_bytes), 0))
                    OVER (ORDER BY repo_id, zone_id, object_id) AS total
                FROM page
             )
             SELECT repo_id, zone_id, object_id, size_bytes, incarnation_id,
                    CASE WHEN total <= $5 THEN inline_bytes END AS inline_bytes,
                    total > $5 AS over_budget
             FROM sized JOIN scope_repositories repo ON repo.id = sized.repo_id
             ORDER BY repo_id, zone_id, object_id",
                vec![
                    after.repo_id.as_str().into(),
                    after.zone_id.as_str().into(),
                    after.object_id.as_str().into(),
                    max_rows.to_i64("rotation row limit")?.into(),
                    max_bytes.to_i64("rotation byte limit")?.into(),
                    active_version.to_be_bytes().to_vec().into(),
                    repos.into(),
                ],
            )
            .await?;
        let mut next = NativeRotationCursor::default();
        let mut objects = Vec::new();
        for row in rows {
            if row.col::<bool>("over_budget")? {
                if objects.is_empty() {
                    return Err(PostgresError::internal_message(
                        "inline object exceeds rotation byte limit",
                    ));
                }
                break;
            }
            next = NativeRotationCursor {
                repo_id: row.col("repo_id")?,
                zone_id: row.col("zone_id")?,
                object_id: row.col("object_id")?,
            };
            if let Some(sealed) = row.col("inline_bytes")? {
                objects.push(NativeInlineCandidate {
                    repo_id: next.repo_id.clone(),
                    incarnation_id: row.col("incarnation_id")?,
                    zone: zone(next.zone_id.clone())?,
                    object_id: object_id(&next.object_id)?,
                    size_bytes: row.u64("size_bytes", "inline object size")?,
                    sealed,
                });
            }
        }
        Ok((next, objects))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_rotate_inline"))]
    pub async fn replace_inline_objects(
        &self,
        repo: Incarnation<'_>,
        replacements: Vec<NativeInlineReplacement>,
    ) -> Result<(), PostgresError> {
        let count = replacements.len();
        let mut zones = Vec::with_capacity(count);
        let mut ids = Vec::with_capacity(count);
        let mut originals = Vec::with_capacity(count);
        let mut updated = Vec::with_capacity(count);
        for item in replacements {
            zones.push(item.zone.as_str().to_string());
            ids.push(item.object_id.to_hex());
            originals.push(item.original);
            updated.push(item.replacement);
        }
        let tx = self.begin_locked(repo.repo_id, "rotate_inline").await?;
        fence_repository(&tx, repo.repo_id, repo.incarnation_id, None).await?;
        let changed = tx
            .pg_exec(
                "UPDATE scope_vcs_objects AS object SET inline_bytes = item.replacement
             FROM unnest($2::text[], $3::text[], $4::bytea[], $5::bytea[])
                  AS item(zone_id, object_id, original, replacement)
             WHERE object.repo_id = $1 AND object.zone_id = item.zone_id
               AND object.object_id = item.object_id AND object.storage_kind = 'inline'
               AND object.inline_bytes = item.original",
                vec![
                    repo.repo_id.into(),
                    zones.into(),
                    ids.into(),
                    originals.into(),
                    updated.into(),
                ],
            )
            .await?
            .rows_affected();
        if changed != count as u64 {
            return Err(PostgresError::conflict(
                "inline objects changed during key rotation",
            ));
        }
        tx.commit().await?;
        Ok(())
    }
}
