use super::{
    DependencyCompletion, bounded_dependency_error, database_u64, database_value, dependency_time,
    dependency_version,
    graph_store::{GRAPH_CODEC_VERSION, encode_graph_bytes},
    reads::{
        CurrentRepository, DependencyGraphCacheKey, MaintainerDependencyGraphState,
        current_repository, full_view_graph_state, maintainer_repository,
    },
};
use crate::{
    db::{
        JobStore, RepositoryStore, begin_metadata_read_snapshot,
        locks::{RepositoryLock, lock_repository},
    },
    error::PostgresError,
};
use scope_domain::{
    dependency_analysis::DependencyCheckStatus, dependency_graph::DependencyGraph,
    repository::repo_id, views::ViewId,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, QueryResult, Statement, TransactionTrait};
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ViewDependencyProjectionRecord {
    pub view_id: ViewId,
    pub status: DependencyCheckStatus,
    pub view_manifest_hash: Option<String>,
    pub graph_key: Option<DependencyGraphCacheKey>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectedViewGraphState {
    pub view_id: ViewId,
    pub status: DependencyCheckStatus,
    pub error: Option<String>,
    pub graph_key: Option<DependencyGraphCacheKey>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ViewProjectionWriteInput {
    pub repo_id: String,
    pub incarnation_id: String,
    pub repo_version: u64,
    pub head_oid: String,
    pub view_id: ViewId,
    pub view_manifest_hash: String,
    pub extractor_versions_key: String,
    pub status: DependencyCheckStatus,
    pub terminal_failure: bool,
    pub error: Option<String>,
    pub graph: Option<DependencyGraph>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ViewJobStatus {
    Pending,
    Ready,
    Failed,
    TerminalFailure,
    Unsupported,
}

impl ViewJobStatus {
    fn from_input(input: &ViewProjectionWriteInput) -> Result<Self, PostgresError> {
        let status = match (input.status, input.terminal_failure) {
            (DependencyCheckStatus::Pending | DependencyCheckStatus::Updating, false) => {
                Self::Pending
            }
            (DependencyCheckStatus::Ready, false) => Self::Ready,
            (DependencyCheckStatus::Unsupported, false) => Self::Unsupported,
            (DependencyCheckStatus::Failed, false) => Self::Failed,
            (DependencyCheckStatus::Failed, true) => Self::TerminalFailure,
            (
                DependencyCheckStatus::Pending
                | DependencyCheckStatus::Updating
                | DependencyCheckStatus::Ready
                | DependencyCheckStatus::Unsupported,
                true,
            ) => {
                return Err(PostgresError::internal_message(
                    "only a failed view projection can be a terminal failure",
                ));
            }
        };
        if status == Self::Ready && input.graph.is_none() {
            return Err(PostgresError::internal_message(
                "a ready view projection requires a graph",
            ));
        }
        if status.is_failure() && input.graph.is_some() {
            return Err(PostgresError::internal_message(
                "a failed view projection cannot store a graph",
            ));
        }
        if !status.is_failure() && input.error.is_some() {
            return Err(PostgresError::internal_message(
                "only a failed view projection can carry an error",
            ));
        }
        Ok(status)
    }

    fn parse(value: &str) -> Result<Self, PostgresError> {
        match value {
            "pending" => Ok(Self::Pending),
            "ready" => Ok(Self::Ready),
            "failed" => Ok(Self::Failed),
            "terminal_failure" => Ok(Self::TerminalFailure),
            "unsupported" => Ok(Self::Unsupported),
            other => Err(PostgresError::internal_message(format!(
                "unknown dependency view job status {other}"
            ))),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Ready => "ready",
            Self::Failed => "failed",
            Self::TerminalFailure => "terminal_failure",
            Self::Unsupported => "unsupported",
        }
    }

    fn is_failure(self) -> bool {
        matches!(self, Self::Failed | Self::TerminalFailure)
    }
}

struct ViewJobRow {
    incarnation_id: String,
    repo_version: u64,
    head_oid: String,
    view_manifest_hash: String,
    status: ViewJobStatus,
    last_error: Option<String>,
}

impl ViewJobRow {
    fn decode(row: &QueryResult) -> Result<Self, PostgresError> {
        Ok(Self {
            incarnation_id: database_value(row, "incarnation_id")?,
            repo_version: database_u64(row, "repo_version", "dependency view job version")?,
            head_oid: database_value(row, "head_oid")?,
            view_manifest_hash: database_value(row, "view_manifest_hash")?,
            status: ViewJobStatus::parse(&database_value::<String>(row, "status")?)?,
            last_error: database_value(row, "last_error")?,
        })
    }
}

fn view_graph_key(
    row: &QueryResult,
    repo_id: &str,
    current: &CurrentRepository,
) -> Result<DependencyGraphCacheKey, PostgresError> {
    Ok(DependencyGraphCacheKey {
        repo_id: repo_id.to_string(),
        incarnation_id: current.incarnation_id.clone(),
        view_id: database_value(row, "view_id")?,
        view_manifest_hash: database_value(row, "view_manifest_hash")?,
        extractor_versions_key: database_value(row, "extractor_versions_key")?,
        head_oid: database_value(row, "head_oid")?,
    })
}

fn view_status(
    job: Option<&ViewJobRow>,
    graph_key: Option<&DependencyGraphCacheKey>,
    current: &CurrentRepository,
) -> (DependencyCheckStatus, Option<String>) {
    let waiting = if graph_key.is_some() {
        DependencyCheckStatus::Updating
    } else {
        DependencyCheckStatus::Pending
    };
    let Some(job) = job else {
        return (waiting, None);
    };
    if !current.is_current(&job.incarnation_id, job.repo_version, &job.head_oid) {
        return (waiting, None);
    }
    match job.status {
        ViewJobStatus::Failed | ViewJobStatus::TerminalFailure => {
            (DependencyCheckStatus::Failed, job.last_error.clone())
        }
        ViewJobStatus::Unsupported => (DependencyCheckStatus::Unsupported, None),
        ViewJobStatus::Ready
            if graph_key.is_some_and(|key| {
                key.view_manifest_hash == job.view_manifest_hash && key.head_oid == job.head_oid
            }) =>
        {
            (DependencyCheckStatus::Ready, None)
        }
        ViewJobStatus::Ready | ViewJobStatus::Pending => (waiting, None),
    }
}

const VIEW_JOB_COLUMNS: &str = "view_id, incarnation_id, repo_version, head_oid, \
     view_manifest_hash, status, last_error";
const VIEW_GRAPH_COLUMNS: &str = "DISTINCT ON (view_id) view_id, view_manifest_hash, \
     extractor_versions_key, head_oid";

impl JobStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "save_view_dependency_projection"))]
    pub async fn save_view_dependency_projection(
        &self,
        input: ViewProjectionWriteInput,
        now_unix: u64,
    ) -> Result<DependencyCompletion, PostgresError> {
        let status = ViewJobStatus::from_input(&input)?;
        let now = dependency_time(now_unix)?;
        let repo_version = dependency_version(input.repo_version)?;
        let error = status
            .is_failure()
            .then(|| bounded_dependency_error(input.error.as_deref().unwrap_or_default()));
        let encoded = match &input.graph {
            Some(graph)
                if graph.commit_oid != input.head_oid
                    || graph.extractor_versions.canonical_key() != input.extractor_versions_key =>
            {
                return Err(PostgresError::internal_message(
                    "view dependency graph identity does not match its projection",
                ));
            }
            Some(graph) => Some(encode_graph_bytes(graph)?),
            None => None,
        };
        let tx = self.db.begin().await?;
        lock_repository(&tx, &input.repo_id, RepositoryLock::MainWrite).await?;
        let Some(current) = current_repository(&tx, &input.repo_id).await? else {
            tx.commit().await?;
            return Ok(DependencyCompletion::Stale);
        };
        let config = current.repo_config()?;
        let views = config.views();
        if views.is_full(&input.view_id) {
            return Err(PostgresError::internal_message(
                "the full view dependency graph is not a view projection",
            ));
        }
        if !current.is_current(&input.incarnation_id, input.repo_version, &input.head_oid)
            || views.get(&input.view_id).is_none()
        {
            tx.commit().await?;
            return Ok(DependencyCompletion::Stale);
        }
        if let Some(bytes) = encoded {
            tx.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "DELETE FROM scope_dependency_graphs
                 WHERE repo_id = $1 AND view_id = $2
                   AND (view_manifest_hash, extractor_versions_key) <> ($3, $4)",
                [
                    input.repo_id.clone().into(),
                    input.view_id.as_str().into(),
                    input.view_manifest_hash.clone().into(),
                    input.extractor_versions_key.clone().into(),
                ],
            ))
            .await?;
            tx.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                r#"
                    INSERT INTO scope_dependency_graphs (
                        repo_id, view_id, view_manifest_hash, extractor_versions_key,
                        incarnation_id, repo_version, head_oid, codec_version, graph_bytes,
                        updated_at_unix
                    ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                    ON CONFLICT (repo_id, view_id, view_manifest_hash, extractor_versions_key)
                    DO UPDATE SET
                        incarnation_id = EXCLUDED.incarnation_id,
                        repo_version = EXCLUDED.repo_version, head_oid = EXCLUDED.head_oid,
                        codec_version = EXCLUDED.codec_version,
                        graph_bytes = EXCLUDED.graph_bytes,
                        updated_at_unix = EXCLUDED.updated_at_unix
                "#,
                [
                    input.repo_id.clone().into(),
                    input.view_id.as_str().into(),
                    input.view_manifest_hash.clone().into(),
                    input.extractor_versions_key.clone().into(),
                    input.incarnation_id.clone().into(),
                    repo_version.into(),
                    input.head_oid.clone().into(),
                    GRAPH_CODEC_VERSION.into(),
                    bytes.into(),
                    now.into(),
                ],
            ))
            .await?;
        }
        tx.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            r#"
                INSERT INTO scope_dependency_view_jobs (
                    repo_id, view_id, incarnation_id, repo_version, head_oid,
                    view_manifest_hash, extractor_versions_key, status, last_error,
                    updated_at_unix
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                ON CONFLICT (repo_id, view_id) DO UPDATE SET
                    incarnation_id = EXCLUDED.incarnation_id,
                    repo_version = EXCLUDED.repo_version, head_oid = EXCLUDED.head_oid,
                    view_manifest_hash = EXCLUDED.view_manifest_hash,
                    extractor_versions_key = EXCLUDED.extractor_versions_key,
                    status = EXCLUDED.status, last_error = EXCLUDED.last_error,
                    updated_at_unix = GREATEST(
                        scope_dependency_view_jobs.updated_at_unix, EXCLUDED.updated_at_unix
                    )
            "#,
            [
                input.repo_id.clone().into(),
                input.view_id.as_str().into(),
                input.incarnation_id.clone().into(),
                repo_version.into(),
                input.head_oid.clone().into(),
                input.view_manifest_hash.clone().into(),
                input.extractor_versions_key.clone().into(),
                status.as_str().into(),
                error.into(),
                now.into(),
            ],
        ))
        .await?;
        tx.commit().await?;
        Ok(DependencyCompletion::Completed)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "load_blob_extractions"))]
    pub async fn load_blob_extractions(
        &self,
        repo_id: &str,
        incarnation_id: &str,
        extractor_version: &str,
        blob_oids: &[String],
    ) -> Result<BTreeMap<String, serde_json::Value>, PostgresError> {
        if blob_oids.is_empty() {
            return Ok(BTreeMap::new());
        }
        self.db
            .query_all_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT blob_oid, extraction FROM scope_dependency_blob_extractions
                 WHERE repo_id = $1 AND incarnation_id = $2 AND extractor_version = $3
                   AND blob_oid = ANY($4::text[])",
                [
                    repo_id.into(),
                    incarnation_id.into(),
                    extractor_version.into(),
                    blob_oids.to_vec().into(),
                ],
            ))
            .await?
            .iter()
            .map(|row| {
                Ok((
                    database_value(row, "blob_oid")?,
                    database_value(row, "extraction")?,
                ))
            })
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "save_blob_extractions"))]
    pub async fn save_blob_extractions(
        &self,
        repo_id: &str,
        incarnation_id: &str,
        extractor_version: &str,
        entries: &[(String, serde_json::Value)],
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        if extractor_version.trim().is_empty()
            || entries.iter().any(|(oid, _)| oid.trim().is_empty())
        {
            return Err(PostgresError::internal_message(
                "blob extractions need a blob OID and extractor version",
            ));
        }
        let now = dependency_time(now_unix)?;
        let unique = entries
            .iter()
            .map(|(oid, extraction)| (oid.as_str(), extraction))
            .collect::<BTreeMap<_, _>>();
        if unique.is_empty() {
            return Ok(());
        }
        let oids = unique.keys().map(|oid| oid.to_string()).collect::<Vec<_>>();
        let extractions = unique
            .values()
            .map(|extraction| serde_json::to_string(extraction).map_err(PostgresError::internal))
            .collect::<Result<Vec<_>, _>>()?;
        self.db
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                r#"
                    INSERT INTO scope_dependency_blob_extractions (
                        repo_id, incarnation_id, blob_oid, extractor_version, extraction,
                        updated_at_unix
                    )
                    SELECT repository.id, repository.incarnation_id, entry.blob_oid, $3,
                        entry.extraction::jsonb, $6
                    FROM scope_repositories repository
                    CROSS JOIN unnest($4::text[], $5::text[]) AS entry(blob_oid, extraction)
                    WHERE repository.id = $1 AND repository.incarnation_id = $2
                    ON CONFLICT (repo_id, incarnation_id, blob_oid, extractor_version)
                    DO UPDATE SET extraction = EXCLUDED.extraction,
                        updated_at_unix = EXCLUDED.updated_at_unix
                "#,
                [
                    repo_id.into(),
                    incarnation_id.into(),
                    extractor_version.into(),
                    oids.into(),
                    extractions.into(),
                    now.into(),
                ],
            ))
            .await?;
        Ok(())
    }
}

impl RepositoryStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "maintainer_view_dependency_projections"))]
    pub async fn maintainer_view_dependency_projections(
        &self,
        owner: &str,
        name: &str,
        user_id: &str,
    ) -> Result<
        Option<(
            MaintainerDependencyGraphState,
            Vec<ViewDependencyProjectionRecord>,
        )>,
        PostgresError,
    > {
        let repo_id = repo_id(owner, name);
        let tx = begin_metadata_read_snapshot(self.db.as_ref()).await?;
        let Some(current) = maintainer_repository(&tx, &repo_id, user_id).await? else {
            tx.commit().await?;
            return Ok(None);
        };
        let jobs = tx
            .query_all_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                format!(
                    "SELECT {VIEW_JOB_COLUMNS} FROM scope_dependency_view_jobs WHERE repo_id = $1"
                ),
                [repo_id.clone().into()],
            ))
            .await?
            .iter()
            .map(|row| {
                Ok((
                    database_value::<String>(row, "view_id")?,
                    ViewJobRow::decode(row)?,
                ))
            })
            .collect::<Result<HashMap<_, _>, PostgresError>>()?;
        let graphs = tx
            .query_all_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                format!(
                    "SELECT {VIEW_GRAPH_COLUMNS} FROM scope_dependency_graphs
                     WHERE repo_id = $1 AND incarnation_id = $2
                     ORDER BY view_id, updated_at_unix DESC"
                ),
                [
                    repo_id.clone().into(),
                    current.incarnation_id.clone().into(),
                ],
            ))
            .await?
            .iter()
            .map(|row| {
                let key = view_graph_key(row, &repo_id, &current)?;
                Ok((key.view_id.clone(), key))
            })
            .collect::<Result<HashMap<_, _>, PostgresError>>()?;
        let config = current.repo_config()?;
        let views = config.views();
        let records = views
            .iter()
            .filter(|definition| !views.is_full(&definition.id))
            .map(|definition| {
                let job = jobs.get(definition.id.as_str());
                let graph_key = graphs.get(definition.id.as_str()).cloned();
                let (status, error) = view_status(job, graph_key.as_ref(), &current);
                ViewDependencyProjectionRecord {
                    view_id: definition.id.clone(),
                    status,
                    view_manifest_hash: job.map(|job| job.view_manifest_hash.clone()),
                    graph_key,
                    error,
                }
            })
            .collect::<Vec<_>>();
        let state = full_view_graph_state(&tx, &repo_id, current).await?;
        tx.commit().await?;
        Ok(Some((state, records)))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "projected_view_dependency_graph_state"))]
    pub async fn projected_view_dependency_graph_state(
        &self,
        owner: &str,
        name: &str,
        viewer_user_id: Option<&str>,
        requested_view: Option<&ViewId>,
    ) -> Result<Option<ProjectedViewGraphState>, PostgresError> {
        let repo_id = repo_id(owner, name);
        let Some((tx, context)) = self
            .begin_read_access_snapshot(&repo_id, viewer_user_id)
            .await?
        else {
            return Ok(None);
        };
        let view_id = match requested_view.or(context.access.reader_view()) {
            Some(view) if context.can_read_view(view) => view.clone(),
            Some(_) | None => {
                tx.commit().await?;
                return Err(PostgresError::permission_denied("view access required"));
            }
        };
        let Some(current) = current_repository(&tx, &repo_id).await? else {
            tx.commit().await?;
            return Ok(None);
        };
        let state = if context.views.is_full(&view_id) {
            let full = full_view_graph_state(&tx, &repo_id, current).await?;
            ProjectedViewGraphState {
                view_id,
                status: full.status,
                error: full.error,
                graph_key: full.graph_key,
            }
        } else {
            let job = tx
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    format!(
                        "SELECT {VIEW_JOB_COLUMNS} FROM scope_dependency_view_jobs
                         WHERE repo_id = $1 AND view_id = $2"
                    ),
                    [repo_id.clone().into(), view_id.as_str().into()],
                ))
                .await?
                .as_ref()
                .map(ViewJobRow::decode)
                .transpose()?;
            let graph_key = tx
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    format!(
                        "SELECT {VIEW_GRAPH_COLUMNS} FROM scope_dependency_graphs
                         WHERE repo_id = $1 AND view_id = $2 AND incarnation_id = $3
                         ORDER BY view_id, updated_at_unix DESC"
                    ),
                    [
                        repo_id.clone().into(),
                        view_id.as_str().into(),
                        current.incarnation_id.clone().into(),
                    ],
                ))
                .await?
                .as_ref()
                .map(|row| view_graph_key(row, &repo_id, &current))
                .transpose()?;
            let (status, error) = view_status(job.as_ref(), graph_key.as_ref(), &current);
            ProjectedViewGraphState {
                view_id,
                status,
                error,
                graph_key,
            }
        };
        tx.commit().await?;
        Ok(Some(state))
    }
}
