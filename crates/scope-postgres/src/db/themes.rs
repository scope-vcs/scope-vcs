use super::{
    AuthStore, RepositoryStore, acquire_aggregate_lock,
    repository_access::lock_read_access,
    sql::{IntColExt, PgConnExt, RowExt},
};
use crate::error::PostgresError;
use scope_domain::repository::RepositoryIncarnation;
use sea_orm::{ConnectionTrait, DatabaseTransaction, TransactionTrait};

pub enum RepoThemeTarget {
    Personal,
    Repository,
}

#[derive(Default)]
pub struct ThemeRead {
    pub version: u64,
    pub theme: Option<String>,
}

impl AuthStore {
    pub async fn account_theme(&self, user_id: &str) -> Result<ThemeRead, PostgresError> {
        current(self.db.as_ref(), None, Some(user_id)).await
    }

    pub async fn publish_account_theme(
        &self,
        user_id: &str,
        expected_version: u64,
        theme: Option<&str>,
        now_unix: u64,
    ) -> Result<u64, PostgresError> {
        let tx = self.db.begin().await?;
        tx.pg_one(
            "SELECT 1 FROM scope_users WHERE id = $1 FOR KEY SHARE",
            [user_id.into()],
        )
        .await?
        .ok_or_else(|| PostgresError::not_found("user not found"))?;
        publish(
            tx,
            None,
            Some(user_id),
            user_id,
            expected_version,
            theme,
            now_unix,
        )
        .await
    }
}

impl RepositoryStore {
    pub async fn theme(
        &self,
        repo_id: &str,
        viewer_user_id: Option<&str>,
        target: RepoThemeTarget,
    ) -> Result<ThemeRead, PostgresError> {
        let (tx, repo) = self
            .begin_read_access_snapshot(repo_id, viewer_user_id)
            .await?
            .ok_or_else(|| PostgresError::not_found("repo not found"))?;
        let personal = match target {
            RepoThemeTarget::Personal => Some(
                viewer_user_id.ok_or_else(|| PostgresError::unauthenticated("sign in required"))?,
            ),
            RepoThemeTarget::Repository => None,
        };
        let theme = current(&tx, Some(&repo.record.incarnation_id), personal).await?;
        tx.commit().await?;
        Ok(theme)
    }

    pub async fn publish_theme(
        &self,
        repo: &RepositoryIncarnation,
        user_id: &str,
        target: RepoThemeTarget,
        expected_version: u64,
        theme: Option<&str>,
        now_unix: u64,
    ) -> Result<u64, PostgresError> {
        let tx = self.db.begin().await?;
        let context = lock_read_access(&tx, repo, user_id).await?;
        let personal = match target {
            RepoThemeTarget::Personal => Some(user_id),
            RepoThemeTarget::Repository => {
                context.ensure_owner()?;
                None
            }
        };
        publish(
            tx,
            Some(repo.incarnation_id()),
            personal,
            user_id,
            expected_version,
            theme,
            now_unix,
        )
        .await
    }
}

async fn current(
    conn: &impl ConnectionTrait,
    incarnation_id: Option<&str>,
    personal_user_id: Option<&str>,
) -> Result<ThemeRead, PostgresError> {
    let Some(row) = conn
        .pg_one(
            "SELECT version, theme FROM scope_themes
             WHERE (incarnation_id = $1 OR ($1 IS NULL AND incarnation_id IS NULL))
               AND (personal_user_id = $2 OR ($2 IS NULL AND personal_user_id IS NULL))
             ORDER BY version DESC LIMIT 1",
            [incarnation_id.into(), personal_user_id.into()],
        )
        .await?
    else {
        return Ok(ThemeRead::default());
    };
    Ok(ThemeRead {
        version: row.u64("version", "theme version")?,
        theme: row.col("theme")?,
    })
}

async fn publish(
    tx: DatabaseTransaction,
    incarnation_id: Option<&str>,
    personal_user_id: Option<&str>,
    user_id: &str,
    expected_version: u64,
    theme: Option<&str>,
    now_unix: u64,
) -> Result<u64, PostgresError> {
    let conflict = || PostgresError::conflict("theme version changed");
    let expected = i64::try_from(expected_version).map_err(|_| conflict())?;
    let key = format!(
        "{}:{}",
        incarnation_id.unwrap_or_default(),
        personal_user_id.unwrap_or_default()
    );
    acquire_aggregate_lock(&tx, "theme", &key).await?;
    let version = tx
        .pg_scalar::<i64>(
            "INSERT INTO scope_themes
                 (incarnation_id, personal_user_id, version, theme, actor_user_id, created_at_unix)
             SELECT $1, $2, COALESCE(MAX(version), 0) + 1, $4, $5, $6
             FROM scope_themes
             WHERE (incarnation_id = $1 OR ($1 IS NULL AND incarnation_id IS NULL))
               AND (personal_user_id = $2 OR ($2 IS NULL AND personal_user_id IS NULL))
             HAVING COALESCE(MAX(version), 0) = $3
             ON CONFLICT DO NOTHING RETURNING version",
            [
                incarnation_id.into(),
                personal_user_id.into(),
                expected.into(),
                theme.into(),
                user_id.into(),
                now_unix.to_i64("theme publication time")?.into(),
            ],
        )
        .await?
        .ok_or_else(conflict)?;
    let oldest = if theme.is_none() {
        version
    } else {
        version - 4
    };
    if oldest > 1 {
        tx.pg_run(
            "DELETE FROM scope_themes
             WHERE (incarnation_id = $1 OR ($1 IS NULL AND incarnation_id IS NULL))
               AND (personal_user_id = $2 OR ($2 IS NULL AND personal_user_id IS NULL))
               AND version < $3",
            [
                incarnation_id.into(),
                personal_user_id.into(),
                oldest.into(),
            ],
        )
        .await?;
    }
    tx.commit().await?;
    version.to_u64("theme version")
}
