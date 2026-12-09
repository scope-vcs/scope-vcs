use super::{
    NativeAnchorSeed,
    anchors::seed_anchors,
    commit::{NativeCommit, commit_zones, lock_repository, write_slab_rows},
    object_rows::write_objects,
    rows::statement,
};
use crate::{
    db::{
        NativeVcsStore,
        github::connections::locked_repository_github_connection,
        json::decode_json,
        locks::{self, RepositoryLock},
    },
    error::PostgresError,
};
use scope_domain::{
    github::connection::GitHubConnectionStatus, repo_config::RepoConfig, views::ZoneId,
};
use scope_vcs::CommittedZone;
use sea_orm::{ConnectionTrait, DatabaseTransaction, TransactionTrait};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeGitImport {
    pub commit: NativeCommit,
    pub git_head_oid: Option<String>,
    pub content_version: u64,
    pub anchors: Vec<NativeAnchorSeed>,
}

async fn exists(
    conn: &impl ConnectionTrait,
    sql: &str,
    repo_id: &str,
) -> Result<bool, PostgresError> {
    Ok(conn
        .query_one_raw(statement(sql, vec![repo_id.into()]))
        .await?
        .is_some())
}

pub(in crate::db) async fn reject_native_backend(
    conn: &impl ConnectionTrait,
    repo_id: &str,
    message: &'static str,
) -> Result<(), PostgresError> {
    if exists(
        conn,
        "SELECT 1 AS present FROM scope_repositories WHERE id = $1 AND vcs_backend = 'native'",
        repo_id,
    )
    .await?
    {
        return Err(PostgresError::conflict(message));
    }
    Ok(())
}

async fn fence_git_repository(
    tx: &DatabaseTransaction,
    import: &NativeGitImport,
) -> Result<(), PostgresError> {
    let commit = &import.commit;
    let repo_id = commit.repo_id.as_str();
    let row = tx
        .query_one_raw(statement(
            "SELECT repo.incarnation_id, repo.vcs_backend, repo.publication_state,
                    repo.repo_config, repo.content_version, head.head_oid
             FROM scope_repositories repo
             LEFT JOIN scope_git_heads head ON head.repo_id = repo.id
             WHERE repo.id = $1 FOR UPDATE OF repo",
            vec![repo_id.into()],
        ))
        .await?
        .ok_or_else(|| PostgresError::not_found("repository not found"))?;
    if row.try_get::<String>("", "incarnation_id")? != commit.incarnation_id {
        return Err(PostgresError::not_found("repository not found"));
    }
    if row.try_get::<String>("", "vcs_backend")? == "native" {
        return Err(PostgresError::conflict(
            "repository already uses native Scope VCS",
        ));
    }
    if row.try_get::<String>("", "publication_state")? != "Ready" {
        return Err(PostgresError::conflict(
            "repository must be ready before it moves to native Scope VCS",
        ));
    }
    let stored: RepoConfig = decode_json(row.try_get("", "repo_config")?)?;
    if stored.files != commit.repo_config.files
        || stored.views() != commit.repo_config.views()
        || stored.history != commit.repo_config.history
    {
        return Err(PostgresError::conflict(
            "repository visibility policy changed during the backfill; retry",
        ));
    }
    let content_version = u64::try_from(row.try_get::<i64>("", "content_version")?)
        .map_err(|_| PostgresError::invalid_input("repository content version is negative"))?;
    if row.try_get::<Option<String>>("", "head_oid")? != import.git_head_oid
        || content_version != import.content_version
    {
        return Err(PostgresError::conflict(
            "main moved during the backfill; retry",
        ));
    }
    let github = import
        .anchors
        .iter()
        .find_map(|seed| seed.github_repository_id);
    if let Some(github_repository_id) = github {
        let connection = locked_repository_github_connection(tx, repo_id).await?;
        if !connection.is_some_and(|connection| {
            connection.status == GitHubConnectionStatus::Connected
                && connection.github_repository_id == github_repository_id
        }) {
            return Err(PostgresError::conflict(
                "the GitHub connection changed during the backfill; retry",
            ));
        }
    }
    reject_import_blockers(tx, repo_id).await
}

async fn reject_import_blockers(
    conn: &impl ConnectionTrait,
    repo_id: &str,
) -> Result<(), PostgresError> {
    if exists(
        conn,
        "SELECT 1 AS present FROM scope_requests
         WHERE repo_id = $1 AND closed_at_unix IS NULL AND merged_at_unix IS NULL
           AND head_oid IS NOT NULL
         LIMIT 1",
        repo_id,
    )
    .await?
    {
        return Err(PostgresError::conflict(
            "close or merge the repository's open change requests before moving it to native Scope VCS",
        ));
    }
    if exists(
        conn,
        "SELECT 1 AS present FROM scope_vcs_zone_frontiers WHERE repo_id = $1 LIMIT 1",
        repo_id,
    )
    .await?
    {
        return Err(PostgresError::conflict(
            "repository already has native history; it cannot be backfilled again",
        ));
    }
    Ok(())
}

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_check_git_import"))]
    pub async fn check_git_import(&self, repo_id: &str) -> Result<(), PostgresError> {
        reject_import_blockers(self.db.as_ref(), repo_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_import_git_main"))]
    pub async fn import_git_main(
        &self,
        import: NativeGitImport,
    ) -> Result<BTreeMap<ZoneId, CommittedZone>, PostgresError> {
        let commit = &import.commit;
        let tx = self.db.begin().await?;
        locks::lock_repository(&tx, &commit.repo_id, RepositoryLock::Lifecycle).await?;
        lock_repository(&tx, &commit.repo_id).await?;
        fence_git_repository(&tx, &import).await?;
        let heads = commit_zones(&tx, commit).await?;
        write_slab_rows(
            &tx,
            (&commit.repo_id, &commit.incarnation_id),
            &commit.slabs,
            &heads,
        )
        .await?;
        write_objects(&tx, &commit.repo_id, &commit.objects).await?;
        tx.execute_raw(statement(
            "UPDATE scope_repositories
             SET vcs_backend = 'native',
                 change_version = change_version + 1,
                 content_version = change_version + 1
             WHERE id = $1",
            vec![commit.repo_id.as_str().into()],
        ))
        .await?;
        if !heads.is_empty() {
            let seqs = heads
                .iter()
                .map(|(zone, head)| (zone.clone(), head.zone_seq))
                .collect();
            let ids = (commit.repo_id.as_str(), commit.incarnation_id.as_str());
            seed_anchors(&tx, ids, &seqs, &import.anchors).await?;
            let now_unix = u64::try_from(commit.occurred_at_unix).unwrap_or_default();
            super::advance_main(&tx, &commit.repo_id, now_unix).await?;
        }
        tx.commit().await?;
        Ok(heads)
    }
}
