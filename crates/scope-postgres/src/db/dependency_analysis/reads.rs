use super::{
    database_u64, database_value,
    graph_store::{GRAPH_CODEC_VERSION, decode_graph_bytes},
};
use crate::{
    db::{
        RepositoryStore, begin_metadata_read_snapshot, decode_json,
        repository_access::repository_access,
    },
    error::PostgresError,
};
use scope_domain::{
    dependency_analysis::{
        DEPENDENCY_ANALYZER_VERSION, DependencyCheck, DependencyCheckStatus, DependencyReport,
        ExtractorVersions,
    },
    dependency_graph::DependencyGraph,
    repo_config::RepoConfig,
    repository::repo_id,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, QueryResult, Statement};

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
    pub(super) head_oid: Option<String>,
    row: QueryResult,
}

impl CurrentRepository {
    pub(super) fn repo_config(&self) -> Result<RepoConfig, PostgresError> {
        decode_json(database_value::<serde_json::Value>(
            &self.row,
            "repo_config",
        )?)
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
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "dependency_check"))]
    pub async fn dependency_check(
        &self,
        owner: &str,
        name: &str,
        user_id: &str,
    ) -> Result<Option<DependencyCheck>, PostgresError> {
        let repo_id = repo_id(owner, name);
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let Some(current) = maintainer_repository(&tx, &repo_id, user_id).await? else {
            tx.commit().await?;
            return Ok(None);
        };
        let report_row = tx
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT incarnation_id, repo_version, head_oid, report
                 FROM scope_dependency_reports
                 WHERE repo_id = $1 AND analyzer_version = $2",
                [repo_id.clone().into(), DEPENDENCY_ANALYZER_VERSION.into()],
            ))
            .await?;
        let report = report_row
            .as_ref()
            .map(|row| decode_json(database_value::<serde_json::Value>(row, "report")?))
            .transpose()?;
        let report_is_current = match &report_row {
            Some(row) => {
                database_value::<String>(row, "incarnation_id")? == current.incarnation_id
                    && database_u64(row, "repo_version", "dependency report repository version")?
                        == current.content_version
                    && Some(database_value::<String>(row, "head_oid")?) == current.head_oid
            }
            None => false,
        };
        let job = dependency_job(&tx, &repo_id).await?;
        let status = job.status(report_is_current, report.is_some(), || {
            report
                .as_ref()
                .is_some_and(DependencyReport::is_unsupported)
        });
        let check = DependencyCheck {
            status,
            report,
            error: job.error,
        };
        tx.commit().await?;
        Ok(Some(check))
    }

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

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "load_dependency_graph"))]
    pub async fn load_dependency_graph(
        &self,
        key: &DependencyGraphCacheKey,
    ) -> Result<Option<DependencyGraph>, PostgresError> {
        let Some(row) = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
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
            ))
            .await?
        else {
            return Ok(None);
        };
        if database_value::<i16>(&row, "codec_version")? != GRAPH_CODEC_VERSION {
            return Err(PostgresError::internal_message(
                "dependency graph uses an unknown codec version",
            ));
        }
        decode_graph_bytes(&database_value::<Vec<u8>>(&row, "graph_bytes")?).map(Some)
    }
}

pub(super) async fn full_view_graph_state<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    current: CurrentRepository,
) -> Result<MaintainerDependencyGraphState, PostgresError> {
    let repo_config = current.repo_config()?;
    let view_id = repo_config.views().full().as_str().to_string();
    let extractor_versions_key = ExtractorVersions::js_ts_default().canonical_key();
    let graph_row = conn
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT view_manifest_hash, repo_version, head_oid
                 FROM scope_dependency_graphs
                 WHERE repo_id = $1 AND view_id = $2 AND extractor_versions_key = $3
                   AND incarnation_id = $4
                 ORDER BY updated_at_unix DESC LIMIT 1",
            [
                repo_id.into(),
                view_id.clone().into(),
                extractor_versions_key.clone().into(),
                current.incarnation_id.clone().into(),
            ],
        ))
        .await?;
    let mut graph_is_current = false;
    let graph_key = match &graph_row {
        Some(row) => {
            let head_oid = database_value::<String>(row, "head_oid")?;
            graph_is_current =
                database_u64(row, "repo_version", "dependency graph repository version")?
                    == current.content_version
                    && current.head_oid.as_deref() == Some(head_oid.as_str());
            Some(DependencyGraphCacheKey {
                repo_id: repo_id.to_string(),
                incarnation_id: current.incarnation_id.clone(),
                view_id,
                view_manifest_hash: database_value::<String>(row, "view_manifest_hash")?,
                extractor_versions_key,
                head_oid,
            })
        }
        None => None,
    };
    let job = dependency_job(conn, repo_id).await?;
    let unsupported = if job.error.is_none() && !job.exists && graph_is_current {
        current_report_is_unsupported(conn, repo_id, &current).await?
    } else {
        false
    };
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
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT repository.incarnation_id, repository.content_version,
                    repository.repo_config, head.head_oid
             FROM scope_repositories repository
             LEFT JOIN scope_git_heads head ON head.repo_id = repository.id
             WHERE repository.id = $1",
            [repo_id.into()],
        ))
        .await?
    else {
        return Ok(None);
    };
    Ok(Some(CurrentRepository {
        incarnation_id: database_value(&row, "incarnation_id")?,
        content_version: database_u64(&row, "content_version", "repository content version")?,
        head_oid: database_value(&row, "head_oid")?,
        row,
    }))
}

async fn dependency_job<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<DependencyJob, PostgresError> {
    let job = conn
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT last_error FROM scope_dependency_analysis_jobs WHERE repo_id = $1",
            [repo_id.into()],
        ))
        .await?;
    Ok(DependencyJob {
        exists: job.is_some(),
        error: job
            .as_ref()
            .map(|row| database_value::<Option<String>>(row, "last_error"))
            .transpose()?
            .flatten(),
    })
}

async fn current_report_is_unsupported<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    current: &CurrentRepository,
) -> Result<bool, PostgresError> {
    let Some(head_oid) = &current.head_oid else {
        return Ok(false);
    };
    let row = conn
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT report FROM scope_dependency_reports
             WHERE repo_id = $1 AND analyzer_version = $2 AND incarnation_id = $3
               AND repo_version = $4 AND head_oid = $5",
            [
                repo_id.into(),
                DEPENDENCY_ANALYZER_VERSION.into(),
                current.incarnation_id.clone().into(),
                super::dependency_version(current.content_version)?.into(),
                head_oid.clone().into(),
            ],
        ))
        .await?;
    Ok(row
        .map(|row| decode_json::<DependencyReport>(database_value(&row, "report")?))
        .transpose()?
        .is_some_and(|report| report.is_unsupported()))
}
