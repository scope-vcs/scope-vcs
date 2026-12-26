use super::{
    files::HEAD_LATERAL,
    graph_store::{GRAPH_CODEC_VERSION, decode_graph_bytes},
};
use crate::db::sql::PgConnExt;
use crate::db::sql::RowExt;
use crate::{
    db::{RepositoryStore, begin_metadata_read_snapshot, repository_access::repository_access},
    error::PostgresError,
};
use scope_domain::{
    dependency_analysis::{DEPENDENCY_ANALYZER_VERSION, DependencyCheckStatus},
    dependency_graph::DependencyGraph,
    repo_config::RepoConfig,
    repository::{RepositoryIncarnation, repo_id},
};
use sea_orm::{ConnectionTrait, QueryResult};

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct DependencyGraphCacheKey {
    pub repo_id: String,
    pub incarnation_id: String,
    pub view_id: String,
    pub view_manifest_hash: String,
    pub extractor_versions_key: String,
    pub head_oid: String,
}

#[derive(Clone, Debug)]
pub struct MaintainerDependencyGraphState {
    pub status: DependencyCheckStatus,
    pub error: Option<String>,
    pub repo_config: RepoConfig,
    pub graph_key: Option<DependencyGraphCacheKey>,
}

pub(super) struct CurrentRepository {
    pub(super) incarnation_id: String,
    pub(super) content_version: u64,
    pub(super) change_version: u64,
    pub(super) head_oid: Option<String>,
    row: QueryResult,
}

impl CurrentRepository {
    pub(super) fn repo_config(&self) -> Result<RepoConfig, PostgresError> {
        self.row.json("repo_config")
    }

    pub(super) fn is_current(
        &self,
        incarnation_id: &str,
        repo_version: u64,
        head_oid: &str,
    ) -> bool {
        self.incarnation_id == incarnation_id
            && self.content_version == repo_version
            && self.head_oid.as_deref() == Some(head_oid)
    }
}

struct DependencyJob {
    exists: bool,
    error: Option<String>,
}

impl DependencyJob {
    fn status(
        &self,
        current: bool,
        retained: bool,
        unsupported: impl FnOnce() -> bool,
    ) -> DependencyCheckStatus {
        if self.error.is_some() {
            DependencyCheckStatus::Failed
        } else if self.exists || !current {
            if retained {
                DependencyCheckStatus::Updating
            } else {
                DependencyCheckStatus::Pending
            }
        } else if unsupported() {
            DependencyCheckStatus::Unsupported
        } else {
            DependencyCheckStatus::Ready
        }
    }
}

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "maintainer_dependency_graph_state"))]
    pub async fn maintainer_dependency_graph_state(
        &self,
        owner: &str,
        name: &str,
        user_id: &str,
    ) -> Result<Option<MaintainerDependencyGraphState>, PostgresError> {
        let repo_id = repo_id(owner, name);
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let Some(current) = maintainer_repository(&tx, &repo_id, user_id).await? else {
            tx.commit().await?;
            return Ok(None);
        };
        let state = full_view_graph_state(&tx, &repo_id, current).await?;
        tx.commit().await?;
        Ok(Some(state))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "dependency_graph_state"))]
    pub async fn dependency_graph_state(
        &self,
        incarnation: &RepositoryIncarnation,
    ) -> Result<Option<MaintainerDependencyGraphState>, PostgresError> {
        let repo_id = incarnation.repository_id();
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let state = match current_repository(&tx, repo_id).await? {
            Some(current) if current.incarnation_id == incarnation.incarnation_id() => {
                Some(full_view_graph_state(&tx, repo_id, current).await?)
            }
            _ => None,
        };
        tx.commit().await?;
        Ok(state)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "load_dependency_graph"))]
    pub async fn load_dependency_graph(
        &self,
        key: &DependencyGraphCacheKey,
    ) -> Result<Option<DependencyGraph>, PostgresError> {
        let Some(row) = self
            .db
            .pg_one(
                "SELECT codec_version, graph_bytes FROM scope_dependency_graphs
                 WHERE repo_id = $1 AND view_id = $2 AND view_manifest_hash = $3
                   AND extractor_versions_key = $4 AND incarnation_id = $5 AND head_oid = $6",
                [
                    key.repo_id.clone().into(),
                    key.view_id.clone().into(),
                    key.view_manifest_hash.clone().into(),
                    key.extractor_versions_key.clone().into(),
                    key.incarnation_id.clone().into(),
                    key.head_oid.clone().into(),
                ],
            )
            .await?
        else {
            return Ok(None);
        };
        if row.col::<i16>("codec_version")? != GRAPH_CODEC_VERSION {
            return Err(PostgresError::internal_message(
                "dependency graph uses an unknown codec version",
            ));
        }
        decode_graph_bytes(&row.col::<Vec<u8>>("graph_bytes")?).map(Some)
    }
}

pub(super) async fn full_view_graph_state<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    current: CurrentRepository,
) -> Result<MaintainerDependencyGraphState, PostgresError> {
    let repo_config = current.repo_config()?;
    let view_id = repo_config.views().full().as_str().to_string();
    let graph_row = conn
        .pg_one(
            "SELECT view_manifest_hash, extractor_versions_key, repo_version, head_oid,
                    analyzer_version, unsupported
                 FROM scope_dependency_graphs
                 WHERE repo_id = $1 AND view_id = $2 AND incarnation_id = $3
                   AND codec_version = $4
                 ORDER BY updated_at_unix DESC LIMIT 1",
            [
                repo_id.into(),
                view_id.clone().into(),
                current.incarnation_id.clone().into(),
                GRAPH_CODEC_VERSION.into(),
            ],
        )
        .await?;
    let mut graph_is_current = false;
    let mut unsupported = false;
    let graph_key = match &graph_row {
        Some(row) => {
            let head_oid = row.col::<String>("head_oid")?;
            graph_is_current = row.u64("repo_version", "dependency graph repository version")?
                == current.content_version
                && current.head_oid.as_deref() == Some(head_oid.as_str())
                && row.col::<String>("analyzer_version")? == DEPENDENCY_ANALYZER_VERSION;
            unsupported = graph_is_current && row.col::<bool>("unsupported")?;
            Some(DependencyGraphCacheKey {
                repo_id: repo_id.to_string(),
                incarnation_id: current.incarnation_id.clone(),
                view_id,
                view_manifest_hash: row.col::<String>("view_manifest_hash")?,
                extractor_versions_key: row.col::<String>("extractor_versions_key")?,
                head_oid,
            })
        }
        None => None,
    };
    let job = dependency_job(conn, repo_id).await?;
    Ok(MaintainerDependencyGraphState {
        status: job.status(graph_is_current, graph_key.is_some(), || unsupported),
        error: job.error,
        repo_config,
        graph_key,
    })
}

pub(super) async fn maintainer_repository<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    user_id: &str,
) -> Result<Option<CurrentRepository>, PostgresError> {
    let Some(access) = repository_access(conn, repo_id, Some(user_id)).await? else {
        return Ok(None);
    };
    if !access.access.is_maintainer() || access.ensure_run_reader().is_err() {
        return Ok(None);
    }
    current_repository(conn, repo_id).await
}

pub(super) async fn current_repository<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<Option<CurrentRepository>, PostgresError> {
    let Some(row) = conn
        .pg_one(
            format!(
                "SELECT repository.incarnation_id, repository.content_version,
                        repository.change_version, repository.repo_config, head.head_oid
                 FROM scope_repositories repository
                 LEFT JOIN {HEAD_LATERAL}
                 WHERE repository.id = $1"
            ),
            [repo_id.into()],
        )
        .await?
    else {
        return Ok(None);
    };
    Ok(Some(CurrentRepository {
        incarnation_id: row.col("incarnation_id")?,
        content_version: row.u64("content_version", "repository content version")?,
        change_version: row.u64("change_version", "repository change version")?,
        head_oid: row.col("head_oid")?,
        row,
    }))
}

async fn dependency_job<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<DependencyJob, PostgresError> {
    let job = conn
        .pg_one(
            "SELECT last_error FROM scope_dependency_analysis_jobs WHERE repo_id = $1",
            [repo_id.into()],
        )
        .await?;
    Ok(DependencyJob {
        exists: job.is_some(),
        error: job
            .as_ref()
            .map(|row| row.col::<Option<String>>("last_error"))
            .transpose()?
            .flatten(),
    })
}
