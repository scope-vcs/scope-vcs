use super::rows::NativeRowExt;
use super::{
    NativeZoneSeqs,
    requests::{frontier_oid, frontiers, main_oid},
    rows::seq_column,
};
use crate::db::sql::{PgConnExt, RowExt};
use crate::{
    db::{
        NativeVcsStore, dependency_analysis::enqueue_current_dependency_analysis,
        github::pushes::queue_main_publication,
    },
    error::PostgresError,
};
use sea_orm::DatabaseTransaction;
use std::collections::BTreeSet;

pub type GitHubMergeParents = BTreeSet<(u64, String)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeMainState {
    pub main_oid: String,
    pub zone_seqs: NativeZoneSeqs,
}

pub(in crate::db) async fn advance_main(
    tx: &DatabaseTransaction,
    repo_id: &str,
    now_unix: u64,
) -> Result<bool, PostgresError> {
    let Some(main_oid) = main_oid(tx, repo_id, None).await? else {
        return Ok(false);
    };
    tx.pg_exec(
        "INSERT INTO scope_vcs_main_states (repo_id, main_oid, repo_seq)
         SELECT $1, $2, MAX(last_repo_seq) FROM scope_vcs_zone_frontiers WHERE repo_id = $1
         HAVING MAX(last_repo_seq) > 0
         ON CONFLICT DO NOTHING",
        vec![repo_id.into(), main_oid.as_str().into()],
    )
    .await?;
    enqueue_current_dependency_analysis(tx, repo_id, now_unix).await?;
    queue_main_publication(tx, repo_id, &main_oid, now_unix).await
}

pub(in crate::db) async fn clear_github_commits(
    tx: &DatabaseTransaction,
    repo_id: &str,
) -> Result<(), PostgresError> {
    tx.pg_run(
        "WITH merges AS (DELETE FROM scope_github_main_merges WHERE repo_id = $1)
         DELETE FROM scope_vcs_github_commits WHERE repo_id = $1",
        vec![repo_id.into()],
    )
    .await
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_github_merge_parents"))]
    pub async fn github_merge_parents(
        &self,
        (repo_id, incarnation_id): (&str, &str),
        github_repository_id: u64,
        full_view: &str,
        through: Option<u64>,
    ) -> Result<GitHubMergeParents, PostgresError> {
        let Some(through) = through else {
            return Ok(GitHubMergeParents::new());
        };
        let rows = self
            .db
            .pg_all(
                "WITH published AS (
                     SELECT COALESCE(MAX(repo_seq), 0) AS repo_seq FROM scope_vcs_github_commits
                     WHERE repo_id = $1 AND github_repository_id = $2 AND incarnation_id = $5
                 )
                 SELECT main.repo_seq, checks.tested_oid AS git_oid
                 FROM scope_vcs_main_states main
                 JOIN scope_requests request ON request.repo_id = main.repo_id
                      AND request.merged_main_oid = main.main_oid
                 JOIN scope_request_check_evaluations checks ON checks.request_id = request.id
                      AND checks.id = request.current_check_evaluation_id
                      AND checks.head_oid = request.merged_head_oid
                 JOIN scope_github_pull_requests carrier ON carrier.request_id = request.id
                      AND carrier.github_repository_id = checks.github_repository_id
                      AND carrier.intent_head_oid = checks.tested_oid
                 WHERE main.repo_id = $1 AND checks.github_repository_id = $2
                   AND request.audience = $3 AND main.repo_seq <= $4
                   AND main.repo_seq > (SELECT repo_seq FROM published)
                   AND request.merged_onto_main_oid <> request.merged_main_oid
                   AND checks.check_private_main_oid IS NULL
                   AND carrier.number IS NOT NULL AND carrier.state IN ('open', 'merged')
                 UNION
                 SELECT COALESCE(merge.repo_seq, main.repo_seq), merge.git_oid
                 FROM scope_github_main_merges merge
                 LEFT JOIN scope_requests request ON request.id = merge.request_id
                 LEFT JOIN scope_vcs_main_states main ON main.repo_id = merge.repo_id
                      AND main.main_oid = request.merged_main_oid
                 WHERE merge.repo_id = $1 AND merge.github_repository_id = $2
                   AND COALESCE(merge.repo_seq, main.repo_seq) <= $4
                   AND COALESCE(merge.repo_seq, main.repo_seq) > (SELECT repo_seq FROM published)",
                vec![
                    repo_id.into(),
                    seq_column(github_repository_id)?.into(),
                    full_view.into(),
                    seq_column(through)?.into(),
                    incarnation_id.into(),
                ],
            )
            .await?;
        rows.iter()
            .map(|row| Ok((row.seq("repo_seq")?, row.col("git_oid")?)))
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_unpublished_github_merge"))]
    pub async fn unpublished_github_merge(
        &self,
        (repo_id, incarnation_id): (&str, &str),
        github_repository_id: u64,
    ) -> Result<Option<String>, PostgresError> {
        self.db
            .pg_one(
                "SELECT merge.git_oid
                 FROM scope_github_main_merges merge
                 LEFT JOIN scope_requests request ON request.id = merge.request_id
                 LEFT JOIN scope_vcs_main_states main ON main.repo_id = merge.repo_id
                      AND main.main_oid = request.merged_main_oid
                 WHERE merge.repo_id = $1 AND merge.github_repository_id = $2
                   AND COALESCE(merge.repo_seq, main.repo_seq) > COALESCE((
                       SELECT MAX(repo_seq) FROM scope_vcs_github_commits
                       WHERE repo_id = $1 AND github_repository_id = $2 AND incarnation_id = $3
                   ), 0)
                 ORDER BY COALESCE(merge.repo_seq, main.repo_seq) DESC LIMIT 1",
                vec![
                    repo_id.into(),
                    seq_column(github_repository_id)?.into(),
                    incarnation_id.into(),
                ],
            )
            .await?
            .map(|row| row.col("git_oid"))
            .transpose()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_main_state"))]
    pub async fn main_state(
        &self,
        repo_id: &str,
    ) -> Result<Option<NativeMainState>, PostgresError> {
        let (incarnation, frontiers) = frontiers(self.db.as_ref(), repo_id, None).await?;
        Ok(
            frontier_oid(&incarnation, &frontiers).map(|main_oid| NativeMainState {
                main_oid,
                zone_seqs: frontiers
                    .into_iter()
                    .map(|(zone, head, _)| (zone, head))
                    .collect(),
            }),
        )
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_main_state_seq"))]
    pub async fn main_state_seq(
        &self,
        repo_id: &str,
        main_oid: &str,
    ) -> Result<Option<u64>, PostgresError> {
        self.db
            .pg_one(
                "SELECT repo_seq FROM scope_vcs_main_states WHERE repo_id = $1 AND main_oid = $2",
                vec![repo_id.into(), main_oid.into()],
            )
            .await?
            .map(|row| row.seq("repo_seq"))
            .transpose()
    }
}
