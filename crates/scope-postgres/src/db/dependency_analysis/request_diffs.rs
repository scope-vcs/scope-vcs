use super::MAX_DEPENDENCY_RETRY_SECONDS;
use crate::db::{
    JobStore,
    sql::{IntColExt, PgConnExt, RowExt},
};
use crate::error::PostgresError;
use scope_domain::{dependency_graph::DependencyGraphDiff, repository::RepositoryIncarnation};
use sea_orm::ConnectionTrait;
use serde::Serialize;

const REQUEST_DIFF_EXTRACTOR: &str = "request-dependency-diff";
const MAX_REQUEST_DIFF_ATTEMPTS: i32 = 5;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct StoredRequestDependencyDiff {
    pub head_oid: String,
    pub versions: String,
    pub key: String,
    pub diff: DependencyGraphDiff,
}

impl JobStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "claim_request_dependency_diff"))]
    pub async fn claim_request_dependency_diff(
        &self,
        versions: &str,
        pushed_after_unix: u64,
        now_unix: u64,
    ) -> Result<Option<(RepositoryIncarnation, String)>, PostgresError> {
        self.db
            .pg_one(
                "WITH candidate AS (
                     SELECT repository.id AS repo_id, repository.incarnation_id,
                            request.id AS request_id, request.head_oid::text AS head_oid,
                            request.pushed_at_unix, attempt.*
                     FROM scope_requests request
                     JOIN scope_repositories repository ON repository.id = request.repo_id
                     LEFT JOIN scope_dependency_blob_extractions stored
                       ON stored.repo_id = repository.id
                      AND stored.incarnation_id = repository.incarnation_id
                      AND stored.blob_oid = request.id AND stored.extractor_version = $1
                      AND stored.extraction ->> 'head_oid' = request.head_oid
                      AND stored.extraction ->> 'versions' = $2
                     CROSS JOIN LATERAL (
                         SELECT COALESCE((stored.extraction ->> 'attempts')::integer, 0) AS attempts,
                                COALESCE((stored.extraction ->> 'retry_at_unix')::bigint, 0) AS retry_at_unix,
                                (stored.extraction -> 'diff') IS NOT NULL AS finished
                     ) attempt
                     WHERE request.closed_at_unix IS NULL AND request.merged_at_unix IS NULL
                       AND request.pushed_at_unix > $3
                 ), claimed AS (
                     SELECT * FROM candidate
                     WHERE finished IS NOT TRUE AND attempts < $5 AND retry_at_unix <= $4
                     ORDER BY attempts, pushed_at_unix DESC, request_id
                     LIMIT 1
                 )
                 INSERT INTO scope_dependency_blob_extractions (
                     repo_id, incarnation_id, blob_oid, extractor_version, extraction,
                     updated_at_unix
                 )
                 SELECT repo_id, incarnation_id, request_id, $1,
                        jsonb_build_object('head_oid', head_oid, 'versions', $2::text,
                            'attempts', attempts + 1,
                            'retry_at_unix', $4 + LEAST($6, 60 * (1::bigint << attempts))),
                        $4
                 FROM claimed
                 ON CONFLICT (repo_id, incarnation_id, blob_oid, extractor_version)
                 DO UPDATE SET extraction = EXCLUDED.extraction,
                     updated_at_unix = EXCLUDED.updated_at_unix
                 WHERE (scope_dependency_blob_extractions.extraction
                            @> (EXCLUDED.extraction - '{attempts,retry_at_unix}'::text[])
                        AND (scope_dependency_blob_extractions.extraction -> 'diff' IS NOT NULL
                             OR scope_dependency_blob_extractions.extraction -> 'attempts'
                                >= EXCLUDED.extraction -> 'attempts')) IS NOT TRUE
                 RETURNING repo_id, incarnation_id, blob_oid",
                [
                    REQUEST_DIFF_EXTRACTOR.into(),
                    versions.into(),
                    pushed_after_unix
                        .to_i64("request dependency diff cutoff")?
                        .into(),
                    now_unix.to_i64("dependency analysis time")?.into(),
                    MAX_REQUEST_DIFF_ATTEMPTS.into(),
                    MAX_DEPENDENCY_RETRY_SECONDS.into(),
                ],
            )
            .await?
            .map(|row| {
                let incarnation = RepositoryIncarnation::new(
                    row.col::<String>("repo_id")?,
                    row.col::<String>("incarnation_id")?,
                )
                .map_err(PostgresError::internal)?;
                Ok((incarnation, row.col("blob_oid")?))
            })
            .transpose()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "load_request_dependency_diff"))]
    pub async fn load_request_dependency_diff(
        &self,
        incarnation: &RepositoryIncarnation,
        request_id: &str,
        key: &str,
    ) -> Result<Option<DependencyGraphDiff>, PostgresError> {
        self.db
            .pg_one(
                "SELECT extraction -> 'diff' AS diff FROM scope_dependency_blob_extractions
                 WHERE repo_id = $1 AND incarnation_id = $2 AND blob_oid = $3
                   AND extractor_version = $4 AND extraction ->> 'key' = $5",
                [
                    incarnation.repository_id().into(),
                    incarnation.incarnation_id().into(),
                    request_id.into(),
                    REQUEST_DIFF_EXTRACTOR.into(),
                    key.into(),
                ],
            )
            .await?
            .map(|row| row.json("diff"))
            .transpose()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "save_request_dependency_diff"))]
    pub async fn save_request_dependency_diff(
        &self,
        incarnation: &RepositoryIncarnation,
        request_id: &str,
        stored: &StoredRequestDependencyDiff,
        now_unix: u64,
    ) -> Result<(), PostgresError> {
        self.db
            .pg_run(
                "INSERT INTO scope_dependency_blob_extractions (
                     repo_id, incarnation_id, blob_oid, extractor_version, extraction,
                     updated_at_unix
                 )
                 SELECT repository.id, repository.incarnation_id, request.id, $4, $5::jsonb, $6
                 FROM scope_requests request
                 JOIN scope_repositories repository ON repository.id = request.repo_id
                 WHERE request.id = $3 AND request.head_oid = $7
                   AND repository.id = $1 AND repository.incarnation_id = $2
                 ON CONFLICT (repo_id, incarnation_id, blob_oid, extractor_version)
                 DO UPDATE SET extraction = EXCLUDED.extraction,
                     updated_at_unix = EXCLUDED.updated_at_unix",
                [
                    incarnation.repository_id().into(),
                    incarnation.incarnation_id().into(),
                    request_id.into(),
                    REQUEST_DIFF_EXTRACTOR.into(),
                    serde_json::to_string(stored)
                        .map_err(PostgresError::internal)?
                        .into(),
                    now_unix.to_i64("dependency analysis time")?.into(),
                    stored.head_oid.clone().into(),
                ],
            )
            .await
    }
}

pub(in crate::db) async fn delete_request_dependency_diff<C: ConnectionTrait>(
    conn: &C,
    (repo_id, request_id): (&str, &str),
) -> Result<(), PostgresError> {
    conn.pg_run(
        "DELETE FROM scope_dependency_blob_extractions
         WHERE repo_id = $1 AND blob_oid = $2 AND extractor_version = $3",
        [
            repo_id.into(),
            request_id.into(),
            REQUEST_DIFF_EXTRACTOR.into(),
        ],
    )
    .await
}
