use super::{
    requests::{frontier_oid, frontiers, main_oid},
    rows::{seq, seq_column, statement},
};
use crate::{
    db::{
        NativeVcsStore, dependency_analysis::enqueue_current_dependency_analysis,
        github::pushes::queue_main_publication, integer_columns::u64_to_i64,
    },
    error::PostgresError,
};
use scope_domain::views::ZoneId;
use sea_orm::{ConnectionTrait, DatabaseTransaction, QueryResult};
use std::collections::BTreeMap;

pub type NativeZoneSeqs = BTreeMap<ZoneId, u64>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeGitHubCommit {
    pub zone_seqs: NativeZoneSeqs,
    pub repo_seq: u64,
    pub git_oid: String,
    pub commit_object: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeMainState {
    pub main_oid: String,
    pub zone_seqs: NativeZoneSeqs,
}

#[derive(Clone, Copy, Debug)]
pub struct NativeGitHubTarget<'a> {
    pub repo_id: &'a str,
    pub incarnation_id: &'a str,
    pub github_repository_id: u64,
}

pub fn native_state_key(seqs: &NativeZoneSeqs) -> String {
    let set = seqs
        .iter()
        .filter(|(_, seq)| **seq > 0)
        .collect::<BTreeMap<_, _>>();
    serde_json::to_string(&set).unwrap_or_default()
}

fn github_commit(row: &QueryResult) -> Result<NativeGitHubCommit, PostgresError> {
    Ok(NativeGitHubCommit {
        zone_seqs: serde_json::from_str(&row.try_get::<String>("", "zone_seqs")?)
            .map_err(PostgresError::internal)?,
        repo_seq: seq(row.try_get("", "repo_seq")?)?,
        git_oid: row.try_get("", "git_oid")?,
        commit_object: row.try_get("", "commit_object")?,
    })
}

const TARGET: &str = "repo_id = $1 AND incarnation_id = $2 AND github_repository_id = $3";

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

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_github_commits"))]
    pub async fn github_commits(
        &self,
        target: NativeGitHubTarget<'_>,
        states: &[NativeZoneSeqs],
    ) -> Result<(Option<NativeGitHubCommit>, Vec<NativeGitHubCommit>), PostgresError> {
        let keys = states.iter().map(native_state_key).collect::<Vec<_>>();
        let rows = self
            .db
            .query_all_raw(statement(
                &format!(
                    "(SELECT *, true AS latest FROM scope_vcs_github_commits WHERE {TARGET}
                      ORDER BY repo_seq DESC LIMIT 1)
                     UNION ALL
                     (SELECT *, false AS latest FROM scope_vcs_github_commits
                      WHERE {TARGET} AND zone_seqs = ANY($4::text[]))"
                ),
                vec![
                    target.repo_id.into(),
                    target.incarnation_id.into(),
                    u64_to_i64(target.github_repository_id, "GitHub repository id")?.into(),
                    keys.into(),
                ],
            ))
            .await?;
        let mut latest = None;
        let mut exact = Vec::new();
        for row in rows {
            let commit = github_commit(&row)?;
            if row.try_get::<bool>("", "latest")? {
                latest = Some(commit);
            } else {
                exact.push(commit);
            }
        }
        Ok((latest, exact))
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_record_github_commits"))]
    pub async fn record_github_commits(
        &self,
        target: NativeGitHubTarget<'_>,
        commits: &[NativeGitHubCommit],
    ) -> Result<(), PostgresError> {
        if commits.is_empty() {
            return Ok(());
        }
        let column = |field: fn(&NativeGitHubCommit) -> String| {
            commits.iter().map(field).collect::<Vec<_>>()
        };
        let repo_seqs = commits
            .iter()
            .map(|commit| seq_column(commit.repo_seq))
            .collect::<Result<Vec<_>, _>>()?;
        self.db
            .execute_raw(statement(
                "INSERT INTO scope_vcs_github_commits (
                    repo_id, incarnation_id, github_repository_id, zone_seqs, repo_seq,
                    git_oid, commit_object
                 )
                 SELECT $1, $2, $3, state.zone_seqs, state.repo_seq, state.git_oid, state.object
                 FROM UNNEST($4::text[], $5::bigint[], $6::text[], $7::text[])
                   AS state(zone_seqs, repo_seq, git_oid, object)
                 ON CONFLICT DO NOTHING",
                vec![
                    target.repo_id.into(),
                    target.incarnation_id.into(),
                    u64_to_i64(target.github_repository_id, "GitHub repository id")?.into(),
                    column(|commit| native_state_key(&commit.zone_seqs)).into(),
                    repo_seqs.into(),
                    column(|commit| commit.git_oid.clone()).into(),
                    column(|commit| commit.commit_object.clone()).into(),
                ],
            ))
            .await?;
        Ok(())
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_published_main_oids"))]
    pub async fn published_main_oids(
        &self,
        target: NativeGitHubTarget<'_>,
        main_oids: &[String],
    ) -> Result<Vec<String>, PostgresError> {
        let rows = self
            .db
            .query_all_raw(statement(
                &format!(
                    "SELECT state.main_oid FROM scope_vcs_main_states state
                     WHERE state.repo_id = $1 AND state.main_oid = ANY($4::text[])
                       AND state.repo_seq <= (
                         SELECT MAX(repo_seq) FROM scope_vcs_github_commits WHERE {TARGET}
                       )"
                ),
                vec![
                    target.repo_id.into(),
                    target.incarnation_id.into(),
                    u64_to_i64(target.github_repository_id, "GitHub repository id")?.into(),
                    main_oids.to_vec().into(),
                ],
            ))
            .await?;
        rows.iter()
            .map(|row| row.try_get("", "main_oid").map_err(PostgresError::from))
            .collect()
    }
}
