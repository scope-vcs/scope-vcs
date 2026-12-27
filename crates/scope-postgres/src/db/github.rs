use super::sql::PgConnExt;

pub(super) mod check_runs;
pub(super) mod connections;
pub(super) mod import_queue;
pub(super) mod issue_imports;
pub(super) mod main_syncs;
pub(super) mod pull_requests;
pub(super) mod pushes;
pub(super) mod read_queue;
pub(super) mod repo_imports;
pub(super) mod required_checks;
pub(super) mod review_bot_statuses;
pub(super) mod review_bots;
pub(super) mod review_imports;
pub(super) mod run_imports;
pub(super) mod skipped_reviews;
pub(super) mod webhook_deliveries;
pub(super) mod workflow_job_log_reads;
pub(super) mod workflow_jobs;
pub(super) mod workflow_retention;
pub(super) mod workflow_runs;

pub(super) async fn end_one_time_import(
    tx: &sea_orm::DatabaseTransaction,
    repo_id: &str,
) -> Result<(), crate::error::PostgresError> {
    let ended = tx
        .pg_exec(
            "DELETE FROM scope_github_connections WHERE repo_id = $1 AND EXISTS (
                SELECT 1 FROM scope_github_main_syncs WHERE repo_id = $1 AND ends_after_import)",
            [repo_id.into()],
        )
        .await?;
    if ended.rows_affected() > 0 {
        forget_github_link(tx, repo_id).await?;
    }
    Ok(())
}

async fn forget_github_link(
    tx: &sea_orm::DatabaseTransaction,
    repo_id: &str,
) -> Result<(), crate::error::PostgresError> {
    super::native_vcs::clear_github_commits(tx, repo_id).await?;
    run_imports::delete_github_run_import(tx, repo_id).await?;
    issue_imports::delete_github_issue_import(tx, repo_id).await?;
    main_syncs::delete_github_main_sync(tx, repo_id).await?;
    review_bots::delete_review_bots(tx, repo_id).await?;
    review_imports::delete_review_imports(tx, repo_id).await
}
