use super::{
    database_value,
    graph_store::{GRAPH_CODEC_VERSION, decode_graph_bytes},
};
use crate::{db::JobStore, error::PostgresError};
use scope_domain::{dependency_graph::DependencyGraph, views::ViewId};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

#[derive(Clone, Copy, Debug)]
pub struct ViewProjectionIdentity<'a> {
    pub repo_id: &'a str,
    pub incarnation_id: &'a str,
    pub view_id: &'a ViewId,
    pub view_manifest_hash: &'a str,
    pub extractor_versions_key: &'a str,
}

impl JobStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "reusable_view_projection"))]
    pub async fn reusable_view_projection(
        &self,
        identity: ViewProjectionIdentity<'_>,
    ) -> Result<Option<DependencyGraph>, PostgresError> {
        let Some(row) = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT graph.graph_bytes FROM scope_dependency_view_jobs job
                 JOIN scope_dependency_graphs graph
                   ON graph.repo_id = job.repo_id AND graph.view_id = job.view_id
                  AND graph.view_manifest_hash = job.view_manifest_hash
                  AND graph.extractor_versions_key = job.extractor_versions_key
                  AND graph.incarnation_id = job.incarnation_id
                  AND graph.head_oid = job.head_oid
                 WHERE job.repo_id = $1 AND job.view_id = $2 AND job.incarnation_id = $3
                   AND job.view_manifest_hash = $4 AND job.extractor_versions_key = $5
                   AND job.status IN ('ready', 'unsupported')
                   AND graph.codec_version = $6",
                [
                    identity.repo_id.into(),
                    identity.view_id.as_str().into(),
                    identity.incarnation_id.into(),
                    identity.view_manifest_hash.into(),
                    identity.extractor_versions_key.into(),
                    GRAPH_CODEC_VERSION.into(),
                ],
            ))
            .await?
        else {
            return Ok(None);
        };
        decode_graph_bytes(&database_value::<Vec<u8>>(&row, "graph_bytes")?).map(Some)
    }
}
