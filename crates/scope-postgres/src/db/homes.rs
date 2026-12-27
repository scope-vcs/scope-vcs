use super::{
    RepositoryStore,
    repository_access::lock_read_access,
    sql::{IntColExt, PgConnExt, RowExt},
};
use crate::error::PostgresError;
use scope_domain::repository::{RepositoryIncarnation, access::RepositoryActor};
use sea_orm::{DatabaseTransaction, TransactionTrait};
use std::collections::BTreeMap;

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
    pub daily_merges: Option<BTreeMap<String, u64>>,
}

impl RepositoryStore {
    pub async fn home(
        &self,
        repo_id: &str,
        viewer_user_id: Option<&str>,
        target: HomeTarget,
        include_owner_activity: bool,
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
        if include_owner_activity
            && target == HomeTarget::Effective
            && repo.access.actor == RepositoryActor::Owner
            && repo.reads_full_view()
        {
            home.daily_merges = Some(daily_merges(&tx, repo_id).await?);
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
        let context = lock_read_access(&tx, repo, user_id).await?;
        let personal = match target {
            HomeTarget::Personal => Some(user_id),
            HomeTarget::Repository => {
                context.ensure_member()?;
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

async fn daily_merges(
    tx: &DatabaseTransaction,
    repo_id: &str,
) -> Result<BTreeMap<String, u64>, PostgresError> {
    tx.pg_all(
        "WITH calendar AS (
            SELECT (CURRENT_TIMESTAMP AT TIME ZONE 'America/Chicago')::date AS today
         ), days AS (
            SELECT today - n AS day FROM calendar, generate_series(0, 34) n
         ), totals AS (
            SELECT (to_timestamp(merged_at_unix) AT TIME ZONE 'America/Chicago')::date AS day,
                   count(*) AS merges
            FROM scope_requests
            WHERE repo_id = $1 AND merged_at_unix IS NOT NULL
              AND COALESCE(closed_at_unix, merged_at_unix) >=
                extract(epoch FROM ((SELECT min(day) FROM days)::timestamp AT TIME ZONE 'America/Chicago'))::bigint
            GROUP BY 1
         )
         SELECT to_char(days.day, 'YYYY-MM-DD') AS day, coalesce(merges, 0) AS merges
         FROM days LEFT JOIN totals USING (day)",
        [repo_id.into()],
    )
    .await?
    .into_iter()
    .map(|row| Ok((row.col("day")?, row.u64("merges", "merge count")?)))
    .collect()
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
        daily_merges: None,
    })
}
