mod baseline;
#[expect(unreachable_pub)]
mod m0084_request_review_bases;
#[expect(unreachable_pub)]
mod m0085_request_check_identity;
#[expect(unreachable_pub)]
mod m0086_private_request_stacks;
#[expect(unreachable_pub)]
mod m0087_stack_auto_merge_stop_reasons;
#[expect(unreachable_pub)]
mod m0088_request_navigation_children_index;
#[expect(unreachable_pub)]
mod m0089_contribution_request_stacks;
#[expect(unreachable_pub)]
mod m0090_job_traceparents;
#[expect(unreachable_pub)]
mod m0091_media_reconcile_once;
#[expect(unreachable_pub)]
mod m0092_request_discussion_line_anchors;
#[expect(unreachable_pub)]
mod m0093_github_main_publication;
#[expect(unreachable_pub)]
mod m0094_github_carrier_pull_requests;
#[expect(unreachable_pub)]
mod m0095_github_review_imports;
#[expect(unreachable_pub)]
mod m0096_github_review_bot_gate;
#[expect(unreachable_pub)]
mod m0097_review_bot_status_carriers;
#[expect(unreachable_pub)]
mod m0098_live_file_views;
#[expect(unreachable_pub)]
mod m0099_request_object_pool;
#[expect(unreachable_pub)]
mod m0100_head_only_run_sources;
#[expect(unreachable_pub)]
mod m0101_main_pool_packs;
#[expect(unreachable_pub)]
mod m0102_projection_file_symlinks;
#[expect(unreachable_pub)]
mod m0103_review_request_times;
#[expect(unreachable_pub)]
mod m0104_request_revision_diff_stats;
#[expect(unreachable_pub)]
mod m0105_view_pool_packs;
#[expect(unreachable_pub)]
mod m0106_git_fetch_advertisements;
#[expect(unreachable_pub)]
mod m0107_delete_request_bundles;
#[expect(unreachable_pub)]
mod m0108_github_pull_request_merges;
#[expect(unreachable_pub)]
mod m0109_main_advanced_by;
#[expect(unreachable_pub)]
mod m0110_request_diff_renames;
#[expect(unreachable_pub)]
mod m0111_remove_native_runs;
#[expect(unreachable_pub)]
mod m0112_remove_github_setup_checks;
#[expect(unreachable_pub)]
mod m0113_pool_pack_lookups;
#[expect(unreachable_pub)]
mod m0114_github_skipped_reviews;
#[expect(unreachable_pub)]
mod m0115_projection_rebuild_queue;

#[cfg(test)]
pub(crate) use baseline::schema_inventory;

use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, Statement, TransactionTrait,
};
use sea_orm_migration::{MigrationTrait, MigratorTrait};
use serde::Serialize;

const MIGRATION_LOCK: &str = "scope:metadata-migrations";
const MIGRATION_TABLE: &str = "seaql_migrations";

pub(crate) struct Migrator;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct PendingMigration {
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct MigrationPlan {
    pub exact: bool,
    #[serde(rename = "metadataRestoreSafe")]
    pub metadata_restore_safe: bool,
    pub applied: Vec<String>,
    pub pending: Vec<PendingMigration>,
}

#[sea_orm_migration::async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        migration_registry()
            .into_iter()
            .map(|entry| entry.migration)
            .collect()
    }
}

struct RegisteredMigration {
    migration: Box<dyn MigrationTrait>,
    metadata_restore_safe: bool,
}

fn migration_registry() -> Vec<RegisteredMigration> {
    vec![
        RegisteredMigration {
            migration: Box::new(baseline::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0084_request_review_bases::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0085_request_check_identity::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0086_private_request_stacks::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0087_stack_auto_merge_stop_reasons::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0088_request_navigation_children_index::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0089_contribution_request_stacks::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0090_job_traceparents::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0091_media_reconcile_once::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0092_request_discussion_line_anchors::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0093_github_main_publication::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0094_github_carrier_pull_requests::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0095_github_review_imports::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0096_github_review_bot_gate::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0097_review_bot_status_carriers::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0098_live_file_views::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0099_request_object_pool::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0100_head_only_run_sources::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0101_main_pool_packs::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0102_projection_file_symlinks::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0103_review_request_times::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0104_request_revision_diff_stats::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0105_view_pool_packs::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0106_git_fetch_advertisements::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0107_delete_request_bundles::Migration),
            metadata_restore_safe: false,
        },
        RegisteredMigration {
            migration: Box::new(m0108_github_pull_request_merges::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0109_main_advanced_by::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0110_request_diff_renames::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0111_remove_native_runs::Migration),
            metadata_restore_safe: false,
        },
        RegisteredMigration {
            migration: Box::new(m0112_remove_github_setup_checks::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0113_pool_pack_lookups::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0114_github_skipped_reviews::Migration),
            metadata_restore_safe: true,
        },
        RegisteredMigration {
            migration: Box::new(m0115_projection_rebuild_queue::Migration),
            metadata_restore_safe: true,
        },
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

pub(crate) async fn apply_in_maintenance(
    db: &DatabaseConnection,
    limits: MigrationLimits,
) -> Result<(), DbErr> {
    let tx = db.begin().await?;
    set_operation_limits(&tx, limits).await?;
    lock_migration_inventory(&tx).await?;
    plan(&tx).await?;
    Migrator::up(&tx, None).await?;
    assert_exact_state(&tx).await?;
    tx.commit().await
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
        } else if plan.applied == [baseline::NAME] {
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
    if limits.lock_timeout_seconds == 0 || limits.statement_timeout_seconds == 0 {
        return Err(DbErr::Custom(
            "migration operation limits must be positive".to_string(),
        ));
    }
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT set_config('lock_timeout', $1, true), set_config('statement_timeout', $2, true)",
        [
            format!("{}s", limits.lock_timeout_seconds).into(),
            format!("{}s", limits.statement_timeout_seconds).into(),
        ],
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
        .map(|entry| entry.migration.name().to_string())
        .collect::<Vec<_>>();
    if !expected.starts_with(&actual) {
        return Err(DbErr::Custom(format!(
            "Scope metadata migration ledger is not a canonical prefix: expected [{}], found [{}]",
            expected.join(", "),
            actual.join(", ")
        )));
    }
    let pending_entries = migrations
        .into_iter()
        .skip(actual.len())
        .collect::<Vec<_>>();
    let metadata_restore_safe = pending_entries
        .iter()
        .all(|entry| entry.metadata_restore_safe);
    let pending = pending_entries
        .into_iter()
        .map(|entry| PendingMigration {
            name: entry.migration.name().to_string(),
        })
        .collect::<Vec<_>>();
    Ok(MigrationPlan {
        exact: pending.is_empty(),
        metadata_restore_safe,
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
