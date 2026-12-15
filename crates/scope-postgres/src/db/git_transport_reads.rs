use super::{
    NativeLivePathObject, RepositoryStore, begin_metadata_read_snapshot, entities,
    repository_access::{
        access_read_from_row, access_select_columns, load_repo_record, repository_views,
    },
    sql::{IntColExt, PgConnExt, RowExt},
};
use crate::error::PostgresError;
use scope_domain::{
    policy::ScopePath,
    repository::{
        RepoLifecycleState, RepoRecord, RepositoryIncarnation,
        access::{RepositoryAccessContext, RepositoryActor},
        repo_id,
    },
    views::{Views, ZoneId},
};
use sea_orm::{ConnectionTrait, QueryResult};

#[derive(Clone, Debug)]
pub struct GitReadSource {
    pub context: RepositoryAccessContext,
    pub public_files_visible: bool,
    pub policy_stale: bool,
    pub repo_config: scope_domain::repo_config::RepoConfig,
}

#[derive(Clone, Debug)]
pub struct LiveFileReadSource {
    pub source: GitReadSource,
    pub objects: Vec<NativeLivePathObject>,
}

fn git_read_source_sql() -> &'static str {
    static SQL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SQL.get_or_init(|| {
        format!(
            "SELECT {},
                    ARRAY(
                      SELECT DISTINCT policy_digest
                      FROM scope_vcs_zone_frontiers
                      WHERE repo_id = repo.id AND head_seq > 0
                    ) AS frontier_policy_digests,
                    ARRAY(
                      SELECT f.zone_id
                      FROM scope_vcs_zone_frontiers f
                      WHERE f.repo_id = repo.id AND f.head_seq > 0
                        AND ($2::text IS NULL OR (repo.owner_user_id <> $2 AND member.user_id IS NULL))
                        AND repo.publication_state = $3
                        AND EXISTS (
                          SELECT 1 FROM scope_vcs_path_versions pv
                          WHERE pv.repo_id = f.repo_id AND pv.zone_id = f.zone_id
                            AND pv.is_latest AND NOT pv.deleted
                            AND pv.path <> '/.scope' AND NOT starts_with(pv.path, '/.scope/')
                        )
                    ) AS non_scope_zones
             FROM scope_repositories repo
             LEFT JOIN scope_repository_members member
               ON member.repo_id = repo.id AND member.user_id = $2 AND member.user_id <> repo.owner_user_id
             WHERE repo.id = $1",
            access_select_columns()
        )
    })
}

fn live_file_read_source_sql() -> &'static str {
    static SQL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SQL.get_or_init(|| {
        format!(
            "WITH repo_row AS ({})
             SELECT repo_row.*,
                    pv.zone_id, pv.mode, pv.object_id, pv.size_bytes, pv.deleted,
                    obj.storage_kind, obj.slab_id, obj.size_bytes AS object_size_bytes,
                    CASE
                      WHEN obj.storage_kind = 'inline' AND pv.size_bytes <= $5 THEN obj.inline_bytes
                      ELSE NULL
                    END AS inline_bytes,
                    slab.object_key, slab.compressed_bytes
             FROM repo_row
             LEFT JOIN scope_vcs_path_versions pv
               ON pv.repo_id = repo_row.r_id
              AND pv.path COLLATE \"C\" = $4 COLLATE \"C\"
              AND pv.is_latest AND NOT pv.deleted
             LEFT JOIN scope_vcs_objects obj
               ON obj.repo_id = pv.repo_id AND obj.zone_id = pv.zone_id
              AND obj.object_id = pv.object_id
             LEFT JOIN scope_vcs_slabs slab
               ON slab.repo_id = obj.repo_id AND slab.zone_id = obj.zone_id
              AND slab.slab_id = obj.slab_id
             ORDER BY pv.zone_id",
            git_read_source_sql()
        )
    })
}

async fn git_read_source_from_row(
    conn: &impl ConnectionTrait,
    row: &QueryResult,
    viewer_user_id: Option<&str>,
) -> Result<Option<GitReadSource>, PostgresError> {
    let read = access_read_from_row(row, viewer_user_id)?;
    let context = read.context;
    let repo_config = read.repo_config;
    let is_public_ready = context.access.actor == RepositoryActor::Public
        && context.record.lifecycle_state == RepoLifecycleState::Ready;
    if is_public_ready && context.views.anyone().is_none() {
        return Ok(None);
    }
    let frontier_policy_digests: Vec<String> = row.col("frontier_policy_digests")?;
    let expected_digest = scope_vcs::policy_digest(&repo_config);
    let policy_stale = frontier_policy_digests
        .iter()
        .any(|digest| expected_digest.is_empty() || digest != &expected_digest);
    let public_files_visible = if !is_public_ready {
        false
    } else if policy_stale {
        super::native_vcs::public_files_visible(conn, &context.record.id, &repo_config).await?
    } else if let Some(anyone) = context.views.anyone() {
        let non_scope_zones: Vec<String> = row.col("non_scope_zones")?;
        let anyone_zones = repo_config.views().view_zones(anyone);
        non_scope_zones
            .iter()
            .any(|zone| ZoneId::parse(zone).is_ok_and(|id| anyone_zones.contains(&id)))
    } else {
        false
    };
    Ok(Some(GitReadSource {
        repo_config,
        context,
        public_files_visible,
        policy_stale,
    }))
}

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "git_read_source"))]
    pub async fn git_read_source(
        &self,
        owner: &str,
        name: &str,
        viewer_user_id: Option<&str>,
    ) -> Result<Option<GitReadSource>, PostgresError> {
        let ready = entities::encode_enum(RepoLifecycleState::Ready)?;
        let Some(row) = self
            .db
            .pg_one(
                git_read_source_sql(),
                vec![
                    repo_id(owner, name).into(),
                    viewer_user_id.into(),
                    ready.into(),
                ],
            )
            .await?
        else {
            return Ok(None);
        };
        git_read_source_from_row(self.db.as_ref(), &row, viewer_user_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "live_file_read_source"))]
    pub async fn live_file_read_source(
        &self,
        owner: &str,
        name: &str,
        viewer_user_id: Option<&str>,
        path: &ScopePath,
        max_inline_bytes: u64,
    ) -> Result<Option<LiveFileReadSource>, PostgresError> {
        let ready = entities::encode_enum(RepoLifecycleState::Ready)?;
        let max_inline = max_inline_bytes.to_i64("max inline bytes")?;
        let rows = self
            .db
            .pg_all(
                live_file_read_source_sql(),
                vec![
                    repo_id(owner, name).into(),
                    viewer_user_id.into(),
                    ready.into(),
                    path.as_str().into(),
                    max_inline.into(),
                ],
            )
            .await?;
        let Some(first) = rows.first() else {
            return Ok(None);
        };
        let Some(source) =
            git_read_source_from_row(self.db.as_ref(), first, viewer_user_id).await?
        else {
            return Ok(None);
        };
        let mut objects = Vec::with_capacity(rows.len());
        for row in &rows {
            if let Some(object) = super::native_vcs::live_path_object_from_row(path, row)? {
                objects.push(object);
            }
        }
        Ok(Some(LiveFileReadSource { source, objects }))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "repository_views"))]
    pub async fn repository_views(
        &self,
        incarnation: &RepositoryIncarnation,
        content_version: u64,
    ) -> Result<Views, PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let record = load_record_at_version(&tx, incarnation, content_version).await?;
        let views = repository_views(&tx, &record.id).await?;
        tx.commit().await?;
        Ok(views)
    }
}

async fn load_record_at_version<C: ConnectionTrait>(
    conn: &C,
    incarnation: &RepositoryIncarnation,
    content_version: u64,
) -> Result<RepoRecord, PostgresError> {
    let record = load_repo_record(conn, incarnation.repository_id())
        .await?
        .ok_or_else(|| PostgresError::not_found("repo not found"))?;
    if record.incarnation() != *incarnation || record.content_version != content_version {
        return Err(PostgresError::conflict(
            "repository content changed while reading its history; retry",
        ));
    }
    Ok(record)
}
