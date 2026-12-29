use super::{ToolError, optional, repository, required, to_value};
use crate::{
    auth::Viewer,
    error::ApiError,
    http::{
        extract::{ScopeUser, paginate},
        github::{
            GitHubWorkflowRunsQuery, get_github_workflow_runs, run_history_connection,
            runs::{get_github_workflow_job_log, open_run},
        },
        responses::{GitHubWorkflowJobLogResponse, github_workflow_run_response},
    },
    persistence::unix_now,
    state::AppState,
    use_cases::github::workflow_jobs::run_jobs,
};
use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Instant};

const PAGE: usize = 16;
const FIRST_BATCH_JOBS: usize = 128;
const LARGEST_BATCH_JOBS: usize = 1024;
const CONTEXT_BYTES: usize = 160;

fn id(value: &Value) -> Result<u64, ToolError> {
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|v| *v > 0 && *v <= i64::MAX as u64)
        .ok_or_else(|| ToolError::Arguments("Expected a positive run or job ID".into()))
}

pub(super) async fn list_runs(
    state: State<AppState>,
    viewer: Viewer,
    args: &Value,
) -> Result<Value, ToolError> {
    let (owner, repo) = repository(args)?;
    let user = viewer
        .account()
        .ok_or_else(|| ApiError::forbidden("Sign in to read builds"))?;
    let query = GitHubWorkflowRunsQuery {
        workflow: optional(args, "workflow")?,
        after: optional(args, "cursor")?,
    };
    to_value(
        get_github_workflow_runs(
            state,
            Path((owner, repo)),
            Query(query),
            ScopeUser(user.clone()),
        )
        .await,
    )
}

pub(super) async fn search(
    state: State<AppState>,
    viewer: Viewer,
    args: &Value,
) -> Result<Value, ToolError> {
    let (owner, repo) = repository(args)?;
    let user = viewer
        .account()
        .ok_or_else(|| ApiError::forbidden("Sign in to read builds"))?;
    let query = required(args, "query")?;
    if query.trim().is_empty() || query.len() > 256 || query.contains(['\n', '\r', '\0']) {
        return Err(ToolError::Arguments(
            "Search for nonblank text on one line, up to 256 bytes".into(),
        ));
    }
    let cursor = optional(args, "cursor")?;
    match (&args["run_id"], &args["job_id"]) {
        (Value::Null, Value::Null) => {
            search_history(&state, &user.id, &owner, &repo, &query, cursor.as_deref()).await
        }
        (Value::Null, _) | (_, Value::Null) => Err(ToolError::Arguments(
            "Supply run_id and job_id together".into(),
        )),
        (run, job) => {
            let path = Path((owner, repo, id(run)?, id(job)?));
            let Json(log) = get_github_workflow_job_log(state, path, viewer).await?;
            search_job(log, &query, cursor.as_deref())
        }
    }
}

pub(super) async fn compare(
    state: &AppState,
    viewer: &Viewer,
    args: &Value,
) -> Result<Value, ToolError> {
    let (owner, repo) = repository(args)?;
    let mut jobs = BTreeMap::<String, BTreeMap<&str, Vec<Value>>>::new();
    let mut result = json!({});
    for (side, key) in [("current", "run_id"), ("baseline", "baseline_run_id")] {
        if key == "baseline_run_id" && args[key].is_null() {
            continue;
        }
        let run = open_run(state, viewer, &owner, &repo, id(&args[key])?).await?;
        let entries = run_jobs(state, &run.connection, &run.detail, unix_now()?).await?;
        result[side] = json!({
            "run": github_workflow_run_response(run.detail.read),
            "refresh_pending": entries.refresh_pending,
        });
        for job in entries.jobs {
            let failed_steps = job
                .steps
                .iter()
                .filter(|s| s.conclusion.is_some_and(|c| c.is_failure()))
                .collect::<Vec<_>>();
            let seconds = job
                .completed_at_unix
                .zip(job.started_at_unix)
                .and_then(|(end, start)| end.checked_sub(start));
            jobs.entry(job.name)
                .or_default()
                .entry(side)
                .or_default()
                .push(json!({
                    "job_id":job.github_job_id,"status":job.status,"conclusion":job.conclusion,
                    "duration_seconds":seconds,"failed_steps":failed_steps,"url":job.html_url,
                }));
        }
    }
    result["jobs"] = json!(jobs);
    Ok(result)
}

fn search_job(
    log: GitHubWorkflowJobLogResponse,
    query: &str,
    cursor: Option<&str>,
) -> Result<Value, ToolError> {
    let GitHubWorkflowJobLogResponse::Kept {
        text, truncated, ..
    } = log
    else {
        return Ok(json!(log));
    };
    let after = cursor
        .unwrap_or("0")
        .parse::<usize>()
        .map_err(|_| invalid_cursor())?;
    let hits = matches(&text, query, after).take(PAGE + 1).collect();
    let (lines, next) = paginate(hits, PAGE, |hit| hit.line.to_string());
    Ok(json!({"state":"kept","truncated":truncated,"matches":lines,"next_cursor":next}))
}

async fn search_history(
    state: &AppState,
    user_id: &str,
    owner: &str,
    repo: &str,
    query: &str,
    cursor: Option<&str>,
) -> Result<Value, ToolError> {
    let mut searched_to = match cursor {
        None => (i64::MAX, i64::MAX),
        Some(s) => s
            .split_once(':')
            .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
            .filter(|(a, b)| *a > 0 && *b > 0)
            .ok_or_else(invalid_cursor)?,
    };
    let connection = run_history_connection(state, user_id, owner, repo)
        .await?
        .ok_or_else(|| ApiError::not_found("No GitHub run history"))?;
    let started = Instant::now();
    let mut hits = Vec::new();
    let mut unavailable = 0;
    let mut searched = 0;
    let mut truncated = 0;
    let mut batch = FIRST_BATCH_JOBS;
    let more_to_search = loop {
        let turn = match state.runtime_budgets.admit_log_search(user_id).await {
            Ok(turn) => turn,
            Err(_) if searched + unavailable > 0 => break true,
            Err(busy) => return Err(busy.into()),
        };
        let rows = state
            .metadata
            .repositories()
            .github_log_search_page(
                &connection.repository_id,
                connection.github_repository_id,
                query,
                searched_to,
                (batch + 1) as i64,
                (CONTEXT_BYTES + 1) as i32,
            )
            .await
            .map_err(ApiError::from)?;
        drop(turn);
        let mut older_jobs = false;
        for (index, row) in rows.iter().enumerate() {
            if index > 0 && (row.over_budget || index == batch || hits.len() == PAGE) {
                older_jobs = true;
                break;
            }
            searched_to = (row.run_id, row.job_id);
            let Some(shortened) = row.truncated else {
                unavailable += 1;
                continue;
            };
            searched += 1;
            truncated += usize::from(shortened);
            if let Some(text) = &row.text
                && let Some(mut line) = matches(text, query, 0).next()
            {
                line.line += row.lines_before as usize;
                hits.push(json!({
                    "run_id": row.run_id, "job_id": row.job_id, "name": row.name,
                    "head_oid": row.head_oid, "truncated": shortened, "match": line,
                }));
            }
        }
        if !older_jobs
            || hits.len() == PAGE
            || started.elapsed() >= state.runtime_budgets.log_search_time()
        {
            break older_jobs;
        }
        batch = LARGEST_BATCH_JOBS.min(batch * 2);
    };
    let next = more_to_search.then(|| format!("{}:{}", searched_to.0, searched_to.1));
    Ok(json!({
        "logs_searched": searched, "logs_unavailable": unavailable, "truncated_logs": truncated,
        "matches": hits, "more_to_search": more_to_search, "next_cursor": next,
    }))
}

#[derive(serde::Serialize)]
struct Hit<'a> {
    line: usize,
    text: &'a str,
    clipped: bool,
}

fn invalid_cursor() -> ToolError {
    ToolError::Arguments("Invalid log search cursor".into())
}

fn matches<'a>(text: &'a str, query: &'a str, after: usize) -> impl Iterator<Item = Hit<'a>> + 'a {
    text.lines()
        .enumerate()
        .skip(after)
        .filter_map(move |(i, line)| {
            let found = line.find(query)?;
            let start = line.ceil_char_boundary(found.saturating_sub(CONTEXT_BYTES));
            let end = line.floor_char_boundary(found + query.len() + CONTEXT_BYTES);
            Some(Hit {
                line: i + 1,
                text: &line[start..end],
                clipped: start > 0 || end < line.len(),
            })
        })
}
