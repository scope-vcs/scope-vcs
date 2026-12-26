use super::locks::{RepositoryLock, lock_repository};
use super::sql::{joined_member_permissions, repo_columns};
use super::{RepositoryStore, begin_metadata_read_snapshot, entities};
use crate::db::sql::IntColExt;
use crate::db::sql::{PgConnExt, RowExt};
use crate::error::PostgresError;
use scope_domain::{
    repository::{
        RepoRecord, RepositoryIncarnation,
        access::{
            RepositoryAccess, RepositoryAccessContext, RepositoryActor,
            repository_access_for_user_id,
        },
        repo_id,
    },
    views::ViewId,
};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseTransaction, EntityTrait, FromQueryResult, QueryFilter,
    QueryResult, QuerySelect,
};

#[derive(FromQueryResult)]
struct AccessRow {
    id: String,
    incarnation_id: String,
    owner_handle: String,
    name: String,
    owner_user_id: String,
    description: Option<String>,
    website_url: Option<String>,
    publication_state: String,
    vcs_backend: String,
    change_version: i64,
    content_version: i64,
}

#[derive(Clone, Debug)]
pub struct RepositoryReadPolicy {
    pub context: RepositoryAccessContext,
    pub policy: scope_domain::policy::Policy,
    pub repo_config: scope_domain::repo_config::RepoConfig,
}

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "repository_read_access"))]
    pub async fn repository_read_access(
        &self,
        owner: &str,
        name: &str,
        viewer_user_id: Option<&str>,
    ) -> Result<Option<RepositoryAccessContext>, PostgresError> {
        let Some(read) =
            load_access(self.db.as_ref(), &repo_id(owner, name), viewer_user_id).await?
        else {
            return Ok(None);
        };
        let public_files_visible = read.public_files_visible(self.db.as_ref()).await?;
        Ok(read
            .context
            .can_read(public_files_visible)
            .then_some(read.context))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "repository_read_policy"))]
    pub async fn repository_read_policy(
        &self,
        owner: &str,
        name: &str,
        viewer_user_id: Option<&str>,
    ) -> Result<Option<RepositoryReadPolicy>, PostgresError> {
        let Some((tx, context)) = self
            .begin_read_access_snapshot(&repo_id(owner, name), viewer_user_id)
            .await?
        else {
            return Ok(None);
        };
        let (policy, repo_config) = load_policy_config(&tx, &context.record.id).await?;
        tx.commit().await?;
        Ok(Some(RepositoryReadPolicy {
            context,
            policy,
            repo_config,
        }))
    }

    pub(super) async fn begin_read_access_snapshot(
        &self,
        repo_id: &str,
        viewer_user_id: Option<&str>,
    ) -> Result<Option<(DatabaseTransaction, RepositoryAccessContext)>, PostgresError> {
        let Some((tx, read, public_files_visible)) =
            self.begin_access_snapshot(repo_id, viewer_user_id).await?
        else {
            return Ok(None);
        };
        if !read.context.can_read(public_files_visible) {
            tx.commit().await?;
            return Ok(None);
        }
        Ok(Some((tx, read.context)))
    }

    pub(super) async fn begin_access_snapshot(
        &self,
        repo_id: &str,
        viewer_user_id: Option<&str>,
    ) -> Result<Option<(DatabaseTransaction, RepositoryAccessRead, bool)>, PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let Some(read) = load_access(&tx, repo_id, viewer_user_id).await? else {
            tx.commit().await?;
            return Ok(None);
        };
        if read.context.access.actor == RepositoryActor::Public
            && read.context.record.lifecycle_state
                == scope_domain::repository::RepoLifecycleState::Ready
            && read.context.views.anyone().is_none()
        {
            tx.commit().await?;
            return Ok(None);
        }
        let public_files_visible = read.public_files_visible(&tx).await?;
        Ok(Some((tx, read, public_files_visible)))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "repository_access"))]
    pub async fn repository_access(
        &self,
        owner: &str,
        name: &str,
        viewer_user_id: Option<&str>,
    ) -> Result<Option<RepositoryAccessContext>, PostgresError> {
        repository_access(self.db.as_ref(), &repo_id(owner, name), viewer_user_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "repository_record"))]
    pub async fn repository_record(
        &self,
        repo_id: &str,
    ) -> Result<Option<RepoRecord>, PostgresError> {
        load_repo_record(self.db.as_ref(), repo_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "repository_policy_config"))]
    pub async fn repository_policy_config(
        &self,
        context: &RepositoryAccessContext,
    ) -> Result<RepositoryReadPolicy, PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let current = repository_access(&tx, &context.record.id, None)
            .await?
            .ok_or_else(|| PostgresError::not_found("repo not found"))?;
        ensure_current_context(context, &current)?;
        let (policy, repo_config) = load_policy_config(&tx, &context.record.id).await?;
        tx.commit().await?;
        Ok(RepositoryReadPolicy {
            context: context.clone(),
            policy,
            repo_config,
        })
    }

    pub async fn main_to_check_against(
        &self,
        context: &RepositoryAccessContext,
        expected_main: Option<&str>,
    ) -> Result<(scope_domain::repo_config::RepoConfig, super::NativeZoneSeqs), PostgresError> {
        let record = &context.record;
        let row = self
            .db
            .pg_one(
                format!(
                    "SELECT repo.repo_config, repo.change_version, repo.content_version, {} AS frontiers
                     FROM scope_repositories repo
                     WHERE repo.id = $1 AND repo.incarnation_id = $2",
                    super::native_vcs::REPOSITORY_FRONTIERS_JSON
                ),
                [
                    record.id.as_str().into(),
                    record.incarnation_id.as_str().into(),
                ],
            )
            .await?
            .ok_or_else(|| PostgresError::conflict("repository changed during merge check"))?;
        if !still_current(
            context,
            row.u64("change_version", "repository change version")?,
            row.u64("content_version", "repository content version")?,
        ) {
            return Err(PostgresError::conflict(
                "repository changed during merge check",
            ));
        }
        let config: scope_domain::repo_config::RepoConfig =
            super::decode_json(row.col("repo_config")?)?;
        let reader = context.access.required_reader_view()?;
        let frontiers = super::native_vcs::frontiers_from_json(row.col("frontiers")?)?;
        let visible = frontiers
            .into_iter()
            .filter(|(zone, ..)| config.views().reads_zone(reader, zone))
            .collect::<Vec<_>>();
        let main = super::native_vcs::frontier_oid(&record.incarnation_id, &visible);
        let empty = scope_vcs::native_empty_main_oid(&record.incarnation_id);
        if main.as_deref().unwrap_or(&empty) != expected_main.unwrap_or(&empty)
            || config.views() != &context.views
        {
            return Err(PostgresError::conflict(
                "repository main or views changed during merge check",
            ));
        }
        Ok((
            config,
            visible
                .into_iter()
                .map(|(zone, seq, _)| (zone, seq))
                .collect(),
        ))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "repository_main_oid"))]
    pub async fn repository_main_oid(
        &self,
        context: &RepositoryAccessContext,
    ) -> Result<Option<String>, PostgresError> {
        self.repository_main_oid_for_view(context, context.access.required_reader_view()?)
            .await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "repository_main_oid_for_view"))]
    pub async fn repository_main_oid_for_view(
        &self,
        context: &RepositoryAccessContext,
        view: &ViewId,
    ) -> Result<Option<String>, PostgresError> {
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let current = repository_access(&tx, &context.record.id, None)
            .await?
            .ok_or_else(|| PostgresError::not_found("repo not found"))?;
        ensure_current_context(context, &current)?;
        if !context.access.can_read_view(&current.views, view) {
            return Err(PostgresError::permission_denied(
                "repository view requires access",
            ));
        }
        let oid = super::native_vcs::view_main_oid(&tx, &context.record.id, &current.views, view)
            .await?
            .unwrap_or_else(|| scope_vcs::native_empty_main_oid(&current.record.incarnation_id));
        tx.commit().await?;
        Ok(Some(oid))
    }
}

pub(super) async fn lock_read_access(
    tx: &DatabaseTransaction,
    repo: &RepositoryIncarnation,
    user_id: &str,
) -> Result<RepositoryAccessContext, PostgresError> {
    Ok(lock_read_policy(tx, repo, user_id).await?.context)
}

pub(super) async fn lock_read_policy(
    tx: &DatabaseTransaction,
    repo: &RepositoryIncarnation,
    user_id: &str,
) -> Result<RepositoryAccessRead, PostgresError> {
    lock_repository(tx, repo.repository_id(), RepositoryLock::Work).await?;
    tx.pg_one(
        "SELECT 1 FROM scope_repositories r CROSS JOIN scope_users u
         WHERE r.id = $1 AND r.incarnation_id = $2 AND u.id = $3
         FOR SHARE OF r FOR KEY SHARE OF u",
        [
            repo.repository_id().into(),
            repo.incarnation_id().into(),
            user_id.into(),
        ],
    )
    .await?
    .ok_or_else(|| PostgresError::not_found("repo or user not found"))?;
    let read = load_access(tx, repo.repository_id(), Some(user_id))
        .await?
        .ok_or_else(|| PostgresError::not_found("repo not found"))?;
    if !read.context.can_read(read.public_files_visible(tx).await?) {
        return Err(PostgresError::not_found("repo not found"));
    }
    Ok(read)
}

pub(super) async fn repository_access<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    viewer_user_id: Option<&str>,
) -> Result<Option<RepositoryAccessContext>, PostgresError> {
    query_access(conn, repo_id, viewer_user_id)
        .await?
        .first()
        .map(|row| access_context(row, viewer_user_id))
        .transpose()
}

pub(super) struct RepositoryAccessRead {
    pub context: RepositoryAccessContext,
    pub(super) repo_config: scope_domain::repo_config::RepoConfig,
}

impl RepositoryAccessRead {
    pub(super) fn depends_on_files(&self) -> bool {
        self.context.access.actor == scope_domain::repository::access::RepositoryActor::Public
            && self.context.record.lifecycle_state
                == scope_domain::repository::RepoLifecycleState::Ready
    }

    pub(super) fn reader_files_probe(&self) -> Option<(ViewId, (String, Vec<String>))> {
        let view = self.context.access.reader_view()?;
        (self.context.access.actor == RepositoryActor::Public
            && self.context.record.lifecycle_state
                == scope_domain::repository::RepoLifecycleState::Ready)
            .then(|| {
                (
                    view.clone(),
                    super::native_vcs::files_probe_values(&self.repo_config, view),
                )
            })
    }

    pub(super) async fn files_visible_after_probe(
        &self,
        conn: &impl ConnectionTrait,
        view: Option<&ViewId>,
        probe: &QueryResult,
    ) -> Result<bool, PostgresError> {
        match view {
            Some(view) => {
                super::native_vcs::files_visible_after_probe(
                    conn,
                    &self.context.record.id,
                    &self.repo_config,
                    view,
                    probe,
                )
                .await
            }
            None => Ok(false),
        }
    }

    pub(super) async fn public_files_visible(
        &self,
        conn: &impl ConnectionTrait,
    ) -> Result<bool, PostgresError> {
        if self.context.access.actor != RepositoryActor::Public
            || self.context.record.lifecycle_state
                != scope_domain::repository::RepoLifecycleState::Ready
            || self.context.views.anyone().is_none()
        {
            return Ok(false);
        }
        super::native_vcs::public_files_visible(conn, &self.context.record.id, &self.repo_config)
            .await
    }
}

#[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "load_access"))]
pub(super) async fn load_access<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    viewer_user_id: Option<&str>,
) -> Result<Option<RepositoryAccessRead>, PostgresError> {
    let rows = query_access(conn, repo_id, viewer_user_id).await?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let context = access_context(row, viewer_user_id)?;
    Ok(Some(RepositoryAccessRead {
        context,
        repo_config: super::decode_json(row.col("repo_config")?)?,
    }))
}

async fn query_access<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    viewer_user_id: Option<&str>,
) -> Result<Vec<QueryResult>, PostgresError> {
    conn.pg_all(access_sql(), [repo_id.into(), viewer_user_id.into()])
        .await
}

fn access_context(
    row: &QueryResult,
    viewer_user_id: Option<&str>,
) -> Result<RepositoryAccessContext, PostgresError> {
    let record = AccessRow::from_query_result(row, "r_")?.try_into_domain()?;
    let permissions = joined_member_permissions(row)?;
    let config: scope_domain::repo_config::RepoConfig =
        super::decode_json(row.col("repo_config")?)?;
    let access = viewer_user_id.map_or_else(
        || RepositoryAccess::anonymous(config.views()),
        |user_id| {
            repository_access_for_user_id(
                &record.owner_user_id,
                record.lifecycle_state,
                permissions,
                user_id,
                config.views(),
            )
        },
    );
    Ok(RepositoryAccessContext {
        record,
        access,
        views: config.views,
    })
}

fn access_columns() -> [entities::repository::Column; 11] {
    use entities::repository::Column;
    [
        Column::Id,
        Column::IncarnationId,
        Column::OwnerHandle,
        Column::Name,
        Column::OwnerUserId,
        Column::Description,
        Column::WebsiteUrl,
        Column::PublicationState,
        Column::VcsBackend,
        Column::ChangeVersion,
        Column::ContentVersion,
    ]
}

fn access_sql() -> &'static str {
    static MEMBERSHIP: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    MEMBERSHIP.get_or_init(|| {
        let membership = format!(
            "SELECT repo.repo_config, {}",
            repo_columns(&access_columns())
        );
        format!(
            "{membership}
             FROM scope_repositories repo
             LEFT JOIN scope_repository_members member
               ON member.repo_id = repo.id AND member.user_id = $2 AND member.user_id <> repo.owner_user_id
             WHERE repo.id = $1"
        )
    })
}

async fn load_policy_config<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<
    (
        scope_domain::policy::Policy,
        scope_domain::repo_config::RepoConfig,
    ),
    PostgresError,
> {
    use entities::repository::{Column, Entity};
    let (policy, config) = Entity::find_by_id(repo_id)
        .select_only()
        .columns([Column::Policy, Column::RepoConfig])
        .into_tuple::<(serde_json::Value, serde_json::Value)>()
        .one(conn)
        .await?
        .ok_or_else(|| PostgresError::not_found("repo not found"))?;
    let policy = serde_json::from_value::<scope_domain::policy::Policy>(policy)
        .map_err(PostgresError::internal)?;
    Ok((
        policy,
        serde_json::from_value(config).map_err(PostgresError::internal)?,
    ))
}

pub(crate) async fn repository_views<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<scope_domain::views::Views, PostgresError> {
    let repo_config = entities::repository::Entity::find_by_id(repo_id.to_string())
        .select_only()
        .column(entities::repository::Column::RepoConfig)
        .into_tuple::<serde_json::Value>()
        .one(conn)
        .await?
        .ok_or_else(|| PostgresError::internal_message("repository is missing"))?;
    let config: scope_domain::repo_config::RepoConfig = super::decode_json(repo_config)?;
    Ok(config.views)
}

pub(super) async fn load_repo_record<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<Option<RepoRecord>, PostgresError> {
    use entities::repository::{Column, Entity};
    let Some(row) = Entity::find()
        .select_only()
        .columns(access_columns())
        .filter(Column::Id.eq(repo_id))
        .into_model::<AccessRow>()
        .one(conn)
        .await?
    else {
        return Ok(None);
    };
    row.try_into_domain().map(Some)
}

impl AccessRow {
    fn try_into_domain(self) -> Result<RepoRecord, PostgresError> {
        Ok(RepoRecord {
            id: self.id,
            incarnation_id: self.incarnation_id,
            owner_handle: self.owner_handle,
            name: self.name,
            owner_user_id: self.owner_user_id,
            description: self.description,
            website_url: self.website_url,
            lifecycle_state: entities::decode_enum(self.publication_state)?,
            vcs_backend: entities::decode_enum(self.vcs_backend)?,
            change_version: self.change_version.to_u64("repository change version")?,
            content_version: self.content_version.to_u64("repository content version")?,
        })
    }
}

fn still_current(
    context: &RepositoryAccessContext,
    change_version: u64,
    content_version: u64,
) -> bool {
    match context.access.actor {
        RepositoryActor::Public => context.record.content_version == content_version,
        RepositoryActor::Member | RepositoryActor::Owner => {
            context.record.change_version == change_version
        }
    }
}

fn ensure_current_context(
    expected: &RepositoryAccessContext,
    current: &RepositoryAccessContext,
) -> Result<(), PostgresError> {
    if current.incarnation() != expected.incarnation()
        || !still_current(
            expected,
            current.record.change_version,
            current.record.content_version,
        )
    {
        return Err(PostgresError::conflict(
            "repository changed while reading metadata; retry",
        ));
    }
    Ok(())
}
