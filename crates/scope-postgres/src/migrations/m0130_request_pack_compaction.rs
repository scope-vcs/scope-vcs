use scope_domain::{
    repository::{
        git::RequestPackScope,
        git_compaction::{REQUEST_PACK_CHAIN_LIMIT, UnorderedRequestPack, order_request_packs},
    },
    views::ViewId,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};
use std::collections::BTreeMap;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0130_request_pack_compaction"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let conn = manager.get_connection();
        conn.execute_unprepared(
            "ALTER TABLE scope_git_pool_packs
                 ADD COLUMN earlier_heads text[] NOT NULL DEFAULT '{}',
                 ADD COLUMN request_position bigint;",
        )
        .await?;
        let (ids, positions) = request_positions(conn).await?;
        conn.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE scope_git_pool_packs packs SET request_position = ordered.position
             FROM unnest($1::text[], $2::bigint[]) AS ordered(id, position)
             WHERE packs.id = ordered.id",
            [ids.into(), positions.into()],
        ))
        .await?;
        conn.execute_unprepared(
            "ALTER TABLE scope_git_pool_packs
                 ADD CONSTRAINT scope_git_pool_pack_request_chain CHECK (
                     (request_id IS NULL) = (request_position IS NULL)
                     AND (request_position IS NULL OR request_position > 0)
                     AND (request_id IS NOT NULL OR cardinality(earlier_heads) = 0)
                 );
             DROP INDEX scope_git_pool_packs_request;
             CREATE UNIQUE INDEX scope_git_pool_packs_request_position
                 ON scope_git_pool_packs (request_id, request_position)
                 WHERE request_id IS NOT NULL;
             ALTER TABLE scope_git_compaction_jobs
                 RENAME COLUMN target_sequence TO generation;",
        )
        .await?;
        conn.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO scope_git_compaction_jobs (
                 repo_id, generation, attempts, next_run_at_unix, created_at_unix, updated_at_unix
             )
             SELECT DISTINCT due.repo_id, 1, 0, due.now, due.now, due.now
             FROM (
                 SELECT packs.repo_id, extract(epoch FROM now())::bigint AS now
                 FROM scope_git_pool_packs packs
                 JOIN scope_requests requests ON requests.id = packs.request_id
                 WHERE requests.closed_at_unix IS NULL AND requests.merged_at_unix IS NULL
                 GROUP BY packs.repo_id, packs.request_id, packs.view_id
                 HAVING count(*) > $1
             ) due
             ON CONFLICT (repo_id) DO UPDATE
             SET generation = scope_git_compaction_jobs.generation + 1,
                 updated_at_unix = GREATEST(
                     scope_git_compaction_jobs.updated_at_unix,
                     EXCLUDED.updated_at_unix
                 )",
            [i64::try_from(REQUEST_PACK_CHAIN_LIMIT)
                .map_err(|error| DbErr::Custom(error.to_string()))?
                .into()],
        ))
        .await?;
        Ok(())
    }
}

async fn request_positions(conn: &impl ConnectionTrait) -> Result<(Vec<String>, Vec<i64>), DbErr> {
    let mut packs = BTreeMap::<String, Vec<UnorderedRequestPack>>::new();
    for row in conn
        .query_all_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT id, request_id, view_id, head_oid, prerequisites, created_at_unix
             FROM scope_git_pool_packs WHERE request_id IS NOT NULL",
        ))
        .await?
    {
        let scope = match row.try_get::<Option<String>>("", "view_id")? {
            Some(view) => RequestPackScope::View(
                ViewId::parse(&view).map_err(|error| DbErr::Custom(error.to_string()))?,
            ),
            None => RequestPackScope::Full,
        };
        packs
            .entry(row.try_get("", "request_id")?)
            .or_default()
            .push(UnorderedRequestPack {
                id: row.try_get("", "id")?,
                scope,
                head_oid: row.try_get("", "head_oid")?,
                prerequisites: row.try_get("", "prerequisites")?,
                created_at_unix: row.try_get("", "created_at_unix")?,
            });
    }
    let mut revisions = BTreeMap::<String, Vec<String>>::new();
    for row in conn
        .query_all_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT request_id, new_head_oid FROM scope_request_revisions
             WHERE request_id IN (
                 SELECT request_id FROM scope_git_pool_packs WHERE request_id IS NOT NULL
             )
             ORDER BY request_id, position",
        ))
        .await?
    {
        revisions
            .entry(row.try_get("", "request_id")?)
            .or_default()
            .push(row.try_get("", "new_head_oid")?);
    }
    let (mut ids, mut positions) = (Vec::new(), Vec::new());
    for (request_id, chain) in packs {
        let heads = revisions.remove(&request_id).unwrap_or_default();
        for (position, id) in (1_i64..).zip(order_request_packs(chain, &heads)) {
            ids.push(id);
            positions.push(position);
        }
    }
    Ok((ids, positions))
}
