use super::{
    NativeZoneSeqs,
    requests::{frontier_oid, frontiers, main_oid},
    rows::{seq, statement},
};
use crate::{
    db::{
        NativeVcsStore, dependency_analysis::enqueue_current_dependency_analysis,
        github::pushes::queue_main_publication,
    },
    error::PostgresError,
};
use sea_orm::{ConnectionTrait, DatabaseTransaction};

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
    tx.execute_raw(statement(
        "INSERT INTO scope_vcs_main_states (repo_id, main_oid, repo_seq)
         SELECT $1, $2, MAX(last_repo_seq) FROM scope_vcs_zone_frontiers WHERE repo_id = $1
         HAVING MAX(last_repo_seq) > 0
         ON CONFLICT DO NOTHING",
        vec![repo_id.into(), main_oid.as_str().into()],
    ))
    .await?;
    enqueue_current_dependency_analysis(tx, repo_id, now_unix).await?;
    queue_main_publication(tx, repo_id, &main_oid, now_unix).await
}

pub(in crate::db) async fn clear_github_commits(
    tx: &DatabaseTransaction,
    repo_id: &str,
) -> Result<(), PostgresError> {
    tx.execute_raw(statement(
        "DELETE FROM scope_vcs_github_commits WHERE repo_id = $1",
        vec![repo_id.into()],
    ))
    .await?;
    Ok(())
}

impl NativeVcsStore {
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
            .query_one_raw(statement(
                "SELECT repo_seq FROM scope_vcs_main_states WHERE repo_id = $1 AND main_oid = $2",
                vec![repo_id.into(), main_oid.into()],
            ))
            .await?
            .map(|row| seq(row.try_get("", "repo_seq")?))
            .transpose()
    }
}
