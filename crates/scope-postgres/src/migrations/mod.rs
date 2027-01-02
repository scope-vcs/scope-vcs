mod baseline;
mod bridge;
mod index_builds;
mod m0147_native_push_receipts;
mod m0148_native_history;
mod m0149_slab_replacement;
mod m0150_request_attachment_binding_history;
mod m0151_github_thread_resolutions;
mod m0152_request_check_build_scripts;
mod m0153_request_presentations;
mod m0154_repository_homes;
mod m0155_themes;
mod m0156_visibility_requests;
mod m0157_visibility_review;
mod m0158_additive_github_main_sync;
mod m0159_additive_request_git_tips;
mod m0160_additive_search_and_delete_indexes;
mod m0161_additive_github_import_once;
mod m0162_additive_request_approaches;
mod m0163_additive_agent_connections;
mod m0164_additive_import_agent_tools;

#[cfg(test)]
pub(crate) use baseline::schema_inventory;

use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, Statement, TransactionTrait,
};
use sea_orm_migration::{MigrationTrait, MigratorTrait};
use serde::Serialize;

const MIGRATION_LOCK: &str = "scope:metadata-migrations";
const MIGRATION_TABLE: &str = "seaql_migrations";
const INDEXES_BUILT_WHILE_SERVING: &[(&str, &[index_builds::NewIndex])] = &[(
    m0160_additive_search_and_delete_indexes::NAME,
    m0160_additive_search_and_delete_indexes::INDEXES,
)];

pub(crate) struct Migrator;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct PendingMigration {
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct MigrationPlan {
    pub exact: bool,
    pub applied: Vec<String>,
    pub pending: Vec<PendingMigration>,
}

#[sea_orm_migration::async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        migration_registry()
    }
}

fn migration_registry() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(baseline::Migration),
        Box::new(m0147_native_push_receipts::Migration),
        Box::new(m0148_native_history::Migration),
        Box::new(m0149_slab_replacement::Migration),
        Box::new(m0150_request_attachment_binding_history::Migration),
        Box::new(m0151_github_thread_resolutions::Migration),
        Box::new(m0152_request_check_build_scripts::Migration),
        Box::new(m0153_request_presentations::Migration),
        Box::new(m0154_repository_homes::Migration),
        Box::new(m0155_themes::Migration),
        Box::new(m0156_visibility_requests::Migration),
        Box::new(m0157_visibility_review::Migration),
        Box::new(m0158_additive_github_main_sync::Migration),
        Box::new(m0159_additive_request_git_tips::Migration),
        Box::new(m0160_additive_search_and_delete_indexes::Migration),
        Box::new(m0161_additive_github_import_once::Migration),
        Box::new(m0162_additive_request_approaches::Migration),
        Box::new(m0163_additive_agent_connections::Migration),
        Box::new(m0164_additive_import_agent_tools::Migration),
    ]
}

#[derive(Clone, Copy, Debug)]
pub struct MigrationLimits {
    pub lock_timeout_seconds: u32,
    pub statement_timeout_seconds: u32,
}

impl Default for MigrationLimits {
    fn default() -> Self {
        Self {
            lock_timeout_seconds: 120,
            statement_timeout_seconds: 3600,
        }
    }
}

impl MigrationLimits {
    fn settings(self) -> Result<[String; 2], DbErr> {
        let seconds = [self.lock_timeout_seconds, self.statement_timeout_seconds];
        if seconds.contains(&0) {
            return Err(DbErr::Custom(
                "migration operation limits must be positive".to_string(),
            ));
        }
        Ok(seconds.map(|seconds| format!("{seconds}s")))
    }
}

pub(crate) async fn apply_in_maintenance(
    db: &DatabaseConnection,
    limits: MigrationLimits,
) -> Result<(), DbErr> {
    build_pending_indexes(db, limits).await?;
    let tx = db.begin().await?;
    set_operation_limits(&tx, limits).await?;
    lock_migration_inventory(&tx).await?;
    if bridge::is_bridged_chain(&plan(&tx).await?.applied) {
        bridge::bridge(&tx).await?;
    }
    Migrator::up(&tx, None).await?;
    assert_exact_state(&tx).await?;
    tx.commit().await
}

async fn build_pending_indexes(
    db: &DatabaseConnection,
    limits: MigrationLimits,
) -> Result<(), DbErr> {
    let plan = plan(db).await?;
    if plan.applied.is_empty() || bridge::is_bridged_chain(&plan.applied) {
        return Ok(());
    }
    let indexes = INDEXES_BUILT_WHILE_SERVING
        .iter()
        .filter(|(migration, _)| {
            plan.pending
                .iter()
                .any(|pending| pending.name == *migration)
        })
        .flat_map(|(_, indexes)| *indexes)
        .collect::<Vec<_>>();
    if indexes.is_empty() {
        return Ok(());
    }
    index_builds::build_while_serving(db, limits, &indexes).await
}

pub(crate) async fn preflight(
    db: &DatabaseConnection,
    limits: MigrationLimits,
) -> Result<MigrationPlan, DbErr> {
    let tx = db.begin().await?;
    let result = async {
        set_operation_limits(&tx, limits).await?;
        lock_migration_inventory(&tx).await?;
        let plan = plan(&tx).await?;
        if plan.applied.is_empty() {
            baseline::assert_empty_schema(&tx).await?;
        } else if bridge::is_bridged_chain(&plan.applied) || plan.applied == [baseline::NAME] {
            baseline::assert_baseline_schema(&tx).await?;
        }
        Ok(plan)
    }
    .await;
    tx.rollback().await?;
    result
}

async fn set_operation_limits<C: ConnectionTrait>(
    db: &C,
    limits: MigrationLimits,
) -> Result<(), DbErr> {
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT set_config('lock_timeout', $1, true), set_config('statement_timeout', $2, true)",
        limits.settings()?.map(Into::into),
    ))
    .await?;
    Ok(())
}

pub(crate) async fn plan<C>(db: &C) -> Result<MigrationPlan, DbErr>
where
    C: ConnectionTrait,
{
    let actual = applied_migration_names(db).await?;
    let migrations = migration_registry();
    let expected = migrations
        .iter()
        .map(|migration| migration.name().to_string())
        .collect::<Vec<_>>();
    let bridged = bridge::is_bridged_chain(&actual);
    if !bridged && !expected.starts_with(&actual) {
        return Err(DbErr::Custom(format!(
            "Scope metadata migration ledger is not a canonical prefix: expected [{}], found [{}]. {}",
            expected.join(", "),
            actual.join(", "),
            bridge::unsupported_ledger_hint()
        )));
    }
    let pending = migrations
        .into_iter()
        .skip(if bridged { 0 } else { actual.len() })
        .map(|migration| PendingMigration {
            name: migration.name().to_string(),
        })
        .collect::<Vec<_>>();
    Ok(MigrationPlan {
        exact: pending.is_empty(),
        applied: actual,
        pending,
    })
}

async fn lock_migration_inventory<C>(db: &C) -> Result<(), DbErr>
where
    C: ConnectionTrait,
{
    db.execute_unprepared(&format!(
        "SELECT pg_advisory_xact_lock(
            hashtextextended('{MIGRATION_LOCK}:' || current_schema(), 0)
        )"
    ))
    .await?;
    Ok(())
}

pub(crate) async fn assert_exact_state<C>(db: &C) -> Result<(), DbErr>
where
    C: ConnectionTrait,
{
    let actual = applied_migration_names(db).await?;
    if actual.is_empty() {
        return Err(DbErr::Custom(
            "Scope metadata migrations have not been applied".to_string(),
        ));
    }
    let expected = migration_names();
    if actual != expected {
        return Err(DbErr::Custom(format!(
            "Scope metadata migration state does not match this binary: expected [{}], found [{}]",
            expected.join(", "),
            actual.join(", ")
        )));
    }
    Ok(())
}

pub(crate) async fn assert_runnable_state<C>(db: &C) -> Result<(), DbErr>
where
    C: ConnectionTrait,
{
    let actual = applied_migration_names(db).await?;
    let only_additive_changes_are_newer = actual
        .strip_prefix(migration_names().as_slice())
        .is_some_and(|newer| newer.iter().all(|name| is_additive(name)));
    if only_additive_changes_are_newer {
        return Ok(());
    }
    assert_exact_state(db).await
}

fn is_additive(name: &str) -> bool {
    name.split_once('_')
        .is_some_and(|(_, change)| change.starts_with("additive_"))
}

async fn applied_migration_names<C>(db: &C) -> Result<Vec<String>, DbErr>
where
    C: ConnectionTrait,
{
    let table_exists = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT to_regclass(
                format('%I.%I', current_schema(), $1)
            ) IS NOT NULL AS exists",
            [MIGRATION_TABLE.into()],
        ))
        .await?
        .ok_or_else(|| DbErr::Custom("PostgreSQL did not report migration state".to_string()))?
        .try_get::<bool>("", "exists")?;
    if !table_exists {
        return Ok(Vec::new());
    }

    db.query_all_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        format!("SELECT version FROM {MIGRATION_TABLE} ORDER BY version"),
    ))
    .await?
    .into_iter()
    .map(|row| row.try_get::<String>("", "version"))
    .collect()
}

fn migration_names() -> Vec<String> {
    let mut names = Migrator::migrations()
        .into_iter()
        .map(|migration| migration.name().to_string())
        .collect::<Vec<_>>();
    names.sort();
    names
}
