use super::{
    RepositoryStore,
    locks::{RepositoryLock, lock_repository},
    repository_access::load_access,
    sql::{IntColExt, PgConnExt, RowExt},
};
use crate::error::PostgresError;
use scope_domain::repository::RepositoryIncarnation;
use sea_orm::{DatabaseTransaction, TransactionTrait};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HomeTarget {
    Personal,
    Repository,
    Effective,
}

#[derive(Default)]
pub struct HomeRead {
    pub version: u64,
    pub html: Option<String>,
}

impl RepositoryStore {
    pub async fn home(
        &self,
        repo_id: &str,
        viewer_user_id: Option<&str>,
        target: HomeTarget,
    ) -> Result<HomeRead, PostgresError> {
        let (tx, repo) = self
            .begin_read_access_snapshot(repo_id, viewer_user_id)
            .await?
            .ok_or_else(|| PostgresError::not_found("repo not found"))?;
        let incarnation = &repo.record.incarnation_id;
        let personal = match target {
            HomeTarget::Repository => None,
            HomeTarget::Effective => viewer_user_id,
            HomeTarget::Personal => Some(
                viewer_user_id.ok_or_else(|| PostgresError::unauthenticated("sign in required"))?,
            ),
        };
        let mut home = current(&tx, incarnation, personal).await?;
        if target == HomeTarget::Effective && personal.is_some() && home.html.is_none() {
            home = current(&tx, incarnation, None).await?;
        }
        tx.commit().await?;
        Ok(home)
    }

    pub async fn publish_home(
        &self,
        repo: &RepositoryIncarnation,
        user_id: &str,
        target: HomeTarget,
        expected_version: u64,
        html: Option<&str>,
        now_unix: u64,
    ) -> Result<u64, PostgresError> {
        let tx = self.db.begin().await?;
        lock_repository(&tx, repo.repository_id(), RepositoryLock::Work).await?;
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
        let read = load_access(&tx, repo.repository_id(), Some(user_id))
            .await?
            .ok_or_else(|| PostgresError::not_found("repo not found"))?;
        if !read.context.can_read(read.public_files_visible(&tx).await?) {
            return Err(PostgresError::not_found("repo not found"));
        }
        let personal = match target {
            HomeTarget::Personal => Some(user_id),
            HomeTarget::Repository => {
                read.context.ensure_member()?;
                None
            }
            HomeTarget::Effective => {
                return Err(PostgresError::invalid_input("effective home is read-only"));
            }
        };
        let conflict = || PostgresError::conflict("home version changed");
        let expected = i64::try_from(expected_version).map_err(|_| conflict())?;
        let version = tx
            .pg_scalar::<i64>(
                "INSERT INTO scope_repository_homes
                     (incarnation_id, personal_user_id, version, html, actor_user_id, created_at_unix)
                 SELECT $1, $2, COALESCE(MAX(version), 0) + 1, $4, $5, $6
                 FROM scope_repository_homes
                 WHERE incarnation_id = $1
                   AND (personal_user_id = $2 OR ($2 IS NULL AND personal_user_id IS NULL))
                 HAVING COALESCE(MAX(version), 0) = $3
                 ON CONFLICT DO NOTHING RETURNING version",
                [
                    repo.incarnation_id().into(),
                    personal.into(),
                    expected.into(),
                    html.into(),
                    user_id.into(),
                    now_unix.to_i64("home publication time")?.into(),
                ],
            )
            .await?
            .ok_or_else(conflict)?;
        let oldest = if html.is_none() { version } else { version - 4 };
        if oldest > 1 {
            tx.pg_run(
                "DELETE FROM scope_repository_homes
                 WHERE incarnation_id = $1 AND personal_user_id IS NOT DISTINCT FROM $2
                   AND version < $3",
                [repo.incarnation_id().into(), personal.into(), oldest.into()],
            )
            .await?;
        }
        tx.commit().await?;
        version.to_u64("home version")
    }
}

async fn current(
    tx: &DatabaseTransaction,
    incarnation_id: &str,
    personal_user_id: Option<&str>,
) -> Result<HomeRead, PostgresError> {
    let Some(row) = tx
        .pg_one(
            "SELECT version, html FROM scope_repository_homes
             WHERE incarnation_id = $1
               AND (personal_user_id = $2 OR ($2 IS NULL AND personal_user_id IS NULL))
             ORDER BY version DESC LIMIT 1",
            [incarnation_id.into(), personal_user_id.into()],
        )
        .await?
    else {
        return Ok(HomeRead::default());
    };
    Ok(HomeRead {
        version: row.u64("version", "home version")?,
        html: row.col("html")?,
    })
}
