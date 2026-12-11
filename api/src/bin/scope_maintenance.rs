use scope_postgres::db::{
    MigrationLimits, apply_maintenance_migrations, migration_plan, migration_preflight,
    verify_schema,
};

const USAGE: &str = r#"usage: scope-maintenance <command>

commands:
  serve                       serve maintenance responses without database access
  preflight                   validate baseline schema and print plan without persisting changes
  plan                        print the pending migration plan as JSON (read-only)
  verify                      require the exact migration ledger (read-only)
  native-check OWNER/REPO     verify native history and objects as JSON (read-only)
  native-restore-help         show the recovery runbook and synthetic drill command
  apply                       apply all pending migrations
  help                        show this help

Migration operation limits (positive seconds; independent of downtime warnings):
  SCOPE_MIGRATION_LOCK_TIMEOUT_SECONDS       default 120
  SCOPE_MIGRATION_STATEMENT_TIMEOUT_SECONDS  default 3600

The release workflow applies migrations while the previous release keeps
serving. If apply fails, rerun the release."#;

const RECOVERY: &str = r#"Native repository recovery

Run a synthetic drill from the repository root with Git and the PostgreSQL
server and client tools installed. Use SCOPE_TEST_POSTGRES_BIN for a non-default
PostgreSQL bin directory.

  devcap cargo test --locked -p api --lib native_restore_isolated_drill -- --nocapture

The test creates disposable databases on a private Unix socket. It dumps a
two-view fixture, releases the source, restores metadata and encrypted objects
separately, and exercises native reads, request diffs and Git clones. It also
checks that deliberately missing and corrupt data fail verification.

Before an incident
  Agree on maximum lost time (RPO) and time to verified service (RTO) with
  operators. Record both with the backup schedule, restore window and owner.
  Save consistent Postgres base backups and continuous WAL. Record the restore
  timestamp, timeline and LSN. Protect every corresponding immutable object
  version, including superseded and deleted versions, throughout that window.
  Save a protected mapping of object keys to provider version IDs and checksums
  and escrow all required key versions independently. Test key recovery.
  Preserve policy updates and mandatory removals in an independent journal.
  Record expected heads, historical samples, request diffs, native file hashes
  and Git trees for each view at the same point.

Restore in isolation
  1. Start the timer. Use an empty private environment with separate storage,
     no public ingress, no worker jobs and no production write credentials.
     Restore the base backup and replay WAL to the chosen point. For a trusted
     logical drill dump, use pg_restore --single-transaction --no-owner
     --no-privileges --dbname=scope_drill BACKUP against a new empty database.
     Logical dumps restore only their snapshot. Use the matching release.
  2. Copy the exact retained object versions into the isolated bucket. Compare
     provider checksums. Inject read-only DATABASE_URL, SCOPE_BUCKET_* settings
     and SCOPE_OBJECT_ENCRYPTION_KEY through the secret manager. Keep secrets
     out of reports. Reconcile pending uploads separately before retiring keys.
  3. Run scope-maintenance verify and then, for each restored repository, run
     scope-maintenance native-check OWNER/REPO > protected-report.json
     This holds one read-only repeatable-read transaction during object reads.
     Use a quiet restore or replica with immutable objects. Expect nonzero exit
     on missing, corrupt or unavailable data. Review each category's count and
     up to 100 examples. Unreferenced rows and spare slab members are advisory.
     Compare provider inventory separately for keys absent from Postgres.
  4. Before allowing readers, replay subsequent policy changes and mandatory
     removals, including erasures, in order. Rebuild affected zones through
     the matching API. Recheck and compare heads, history, open requests and
     diffs, fresh native clones and Git exports across views against adjusted
     expectations. Verify excluded bytes stay absent from history and objects.
     Keep failures isolated. Require operator sign-off before cutover.
  5. Record elapsed time through verification and the interval from the last
     recovered commit to the incident. Compare with RTO and RPO. Repeat after
     changes to archives, placement or encryption.

Rollback
  Deploy compatible readers to every API, worker and restore tool before
  writing the first segment. Once a segment exists, keep archive-aware
  readers and policy rebuilds even when both switches are disabled.
  Older binaries can omit archived operations and fail to erase old paths.

Inventory
  Compare protected reports over time. database_bytes covers the whole DB.
  logical_bytes counts object rows once. inline_bytes and slab_bytes count
  encrypted payloads and recorded slab lengths. Key maps count blobs or slabs.
  Pending versions come from unauthenticated headers. A pending row may precede
  its upload. pending_without_object counts these rows separately.
  Each zone reports inclusive missing delta ranges starting at sequence 1.
  earliest_replayable_delta is set only after successful verification.
  Treat history through history_floor as unavailable for replay even if old
  rows remain. Investigate advances on every worker while pruning is disabled.
  Compare earlier backups to fill gaps. Mark uncovered ranges irrecoverable
  only after checking retention and mandatory removals. Size capacity from
  growth and compare repository lock wait/hold and clone, sync and push latency
  from application telemetry alongside each inventory."#;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args.next().ok_or_else(|| anyhow::anyhow!(USAGE))?;
    if command == "native-check" {
        let repo = args
            .next()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!(USAGE))?;
        if args.next().is_some() {
            anyhow::bail!(USAGE);
        }
        return api::native_integrity::run(maintenance_database_url()?, &repo).await;
    }
    if args.next().is_some() {
        anyhow::bail!(USAGE);
    }
    if matches!(command.as_str(), "help" | "-h" | "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    if command == "native-restore-help" {
        println!("{RECOVERY}");
        return Ok(());
    }
    if command == "serve" {
        return api::maintenance_http::serve().await;
    }
    let database_url = maintenance_database_url()?;

    match command.as_str() {
        "preflight" => {
            println!(
                "{}",
                serde_json::to_string(
                    &migration_preflight(database_url, migration_limits()?).await?
                )?
            );
        }
        "plan" => {
            println!(
                "{}",
                serde_json::to_string(&migration_plan(database_url).await?)?
            );
        }
        "apply" => {
            apply_maintenance_migrations(database_url.clone(), migration_limits()?).await?;
            verify_schema(database_url).await?;
            println!(r#"{{"exact":true,"migration":"applied"}}"#);
        }
        "verify" => {
            verify_schema(database_url).await?;
            println!(r#"{{"exact":true}}"#);
        }
        _ => anyhow::bail!(USAGE),
    }
    Ok(())
}

fn maintenance_database_url() -> anyhow::Result<String> {
    #[cfg(feature = "local-dev")]
    if api::dev::is_local_dev_env() {
        return api::dev::local_maintenance_database_url();
    }

    std::env::var("DATABASE_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("DATABASE_URL is required for Scope metadata storage"))
}

fn migration_limits() -> anyhow::Result<MigrationLimits> {
    let defaults = MigrationLimits::default();
    Ok(MigrationLimits {
        lock_timeout_seconds: operation_limit(
            "SCOPE_MIGRATION_LOCK_TIMEOUT_SECONDS",
            defaults.lock_timeout_seconds,
        )?,
        statement_timeout_seconds: operation_limit(
            "SCOPE_MIGRATION_STATEMENT_TIMEOUT_SECONDS",
            defaults.statement_timeout_seconds,
        )?,
    })
}

fn operation_limit(name: &str, default: u32) -> anyhow::Result<u32> {
    let value = match std::env::var(name) {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => return Ok(default),
        Err(error) => return Err(error.into()),
    };
    value
        .parse::<u32>()
        .map_err(|error| anyhow::anyhow!("{name} must be a number of seconds: {error}"))
}
