use crate::{
    auth::random_token,
    error::ApiError,
    github::{GitHubApp, ListedIssue},
    persistence::generate_prefixed_id,
    persistence::unix_now,
    state::AppState,
    use_cases::github::{
        pushes::JobFailure,
        review_imports::full_view_context,
        run_imports::{ClaimedImport, announce_import_change, finish_claimed_import},
    },
};
use futures_util::{StreamExt, future::join_all, stream};
use scope_domain::{
    github::{connection::GitHubConnection, issue_import::GitHubIssueImport},
    requests::{GitHubIssue, GitHubIssueComment},
};
use scope_postgres::db::{GitHubIssueToImport, ImportGitHubIssuesCommand, SkippedGitHubIssue};
use std::{collections::BTreeMap, slice};

const LEASE_SECS: u64 = 10 * 60;
const ISSUES_PER_ANNOUNCEMENT: usize = 25;
const ISSUES_PER_READ: usize = 25;
const COMMENTS_PER_READ: u64 = 250;
const ISSUES_PER_SAVE: usize = 10;
const READS_AT_ONCE: usize = 4;
const REPOSITORY_UNREACHABLE: &str =
    "The Scope GitHub App can no longer reach this GitHub repository.";

pub(crate) async fn import_due_github_issues(
    state: &AppState,
    now_unix: u64,
) -> Result<usize, ApiError> {
    let claim_token = random_token(
        "github_issue_import_claim_",
        "failed to generate issue import claim token",
    )?;
    let Some(import) = state
        .metadata
        .repositories()
        .claim_due_github_issue_imports(
            &claim_token,
            now_unix,
            now_unix.saturating_add(LEASE_SECS),
            1,
        )
        .await?
        .pop()
    else {
        return Ok(0);
    };
    let imported = import_issues(state, &import, &claim_token).await;
    finish_claimed_import(
        state,
        ClaimedImport {
            subject: "GitHub issues",
            repo_id: &import.repository_id,
            attempts: import.attempts,
        },
        imported,
        now_unix,
        async |outcome, now_unix| {
            state
                .metadata
                .repositories()
                .finish_github_issue_import(&import.repository_id, &claim_token, outcome, now_unix)
                .await
        },
    )
    .await;
    Ok(1)
}

async fn import_issues(
    state: &AppState,
    import: &GitHubIssueImport,
    claim_token: &str,
) -> Result<(), JobFailure> {
    let app = state.github_app()?;
    let repositories = state.metadata.repositories();
    let repo_id = import.repository_id.as_str();
    let connected = super::connected_github(state, repo_id, import.github_repository_id);
    let Some(connection) = connected.await? else {
        return Err(JobFailure::GiveUp(
            "This repository is no longer connected to that GitHub repository.".to_string(),
        ));
    };
    let repo = full_view_context(state, repo_id).await?;
    let installation = app
        .installation(connection.installation_id)
        .await
        .map_err(github_failure)?;
    if let Some(refusal) = import.refusal(&repo.views, &installation) {
        return Err(JobFailure::GiveUp(refusal));
    }
    if !repositories
        .restart_github_issue_import_reading(repo_id, claim_token)
        .await?
    {
        return Err(JobFailure::Stale);
    }
    let mut read = 0;
    for page in 1.. {
        if !repositories
            .renew_github_issue_import_lease(
                repo_id,
                claim_token,
                unix_now()?.saturating_add(LEASE_SECS),
            )
            .await?
        {
            return Err(JobFailure::Stale);
        }
        let listed = app
            .open_issues(
                connection.installation_id,
                &connection.github_full_name,
                page,
            )
            .await
            .map_err(github_failure)?
            .ok_or_else(|| JobFailure::GiveUp(REPOSITORY_UNREACHABLE.to_string()))?;
        let mut groups = stream::iter(read_together(listed.issues)).chunks(READS_AT_ONCE);
        while let Some(groups) = groups.next().await {
            let groups = groups
                .into_iter()
                .map(|group| with_comments(state, app, &connection, group));
            for group in join_all(groups).await {
                for issues in group?.chunks(ISSUES_PER_SAVE) {
                    import_together(state, repo_id, claim_token, issues).await?;
                    let announced = read / ISSUES_PER_ANNOUNCEMENT;
                    read += issues.len();
                    if read / ISSUES_PER_ANNOUNCEMENT > announced {
                        announce_import_change(state, repo_id).await;
                    }
                }
            }
        }
        if !listed.more {
            break;
        }
    }
    Ok(())
}

fn read_together(issues: Vec<ListedIssue>) -> Vec<Vec<ListedIssue>> {
    let mut groups = Vec::<Vec<ListedIssue>>::new();
    let mut comments = 0;
    for issue in issues {
        comments += issue.comment_count;
        match groups.last_mut() {
            Some(group) if group.len() < ISSUES_PER_READ && comments <= COMMENTS_PER_READ => {
                group.push(issue);
            }
            _ => {
                comments = issue.comment_count;
                groups.push(vec![issue]);
            }
        }
    }
    groups
}

async fn with_comments(
    state: &AppState,
    app: &GitHubApp,
    connection: &GitHubConnection,
    group: Vec<ListedIssue>,
) -> Result<Vec<(GitHubIssue, Vec<GitHubIssueComment>)>, JobFailure> {
    let requests = state.metadata.requests();
    let repo_id = connection.repository_id.as_str();
    let (installation_id, full_name) = (connection.installation_id, &connection.github_full_name);
    let mut unread = BTreeMap::new();
    for listed in &group {
        let number = listed.issue.number;
        if listed.comment_count > 0
            && requests
                .request_by_github_issue_number(repo_id, number)
                .await?
                .is_none()
        {
            unread.insert(number, listed.comment_count);
        }
    }
    let read = app
        .comments_of_issues(installation_id, full_name, &unread)
        .await;
    let mut comments = match read {
        Ok(comments) => comments,
        Err(error) if error.retry_at_unix().is_some() => return Err(error.into()),
        Err(error) => {
            tracing::warn!(
                repo_id,
                error = %error.operator_diagnostic(),
                "reading the comments of these GitHub issues one issue at a time"
            );
            BTreeMap::new()
        }
    };
    unread.retain(|number, _| !comments.contains_key(number));
    for number in unread.into_keys() {
        let read = app
            .issue_comments(installation_id, full_name, number)
            .await
            .map_err(github_failure)?
            .ok_or_else(|| JobFailure::Retry(format!("GitHub could not find issue #{number}.")))?;
        comments.insert(number, read);
    }
    Ok(group
        .into_iter()
        .map(|ListedIssue { issue, .. }| {
            let comments = comments.remove(&issue.number).unwrap_or_default();
            (issue, comments)
        })
        .collect())
}

async fn import_together(
    state: &AppState,
    repo_id: &str,
    claim_token: &str,
    issues: &[(GitHubIssue, Vec<GitHubIssueComment>)],
) -> Result<(), JobFailure> {
    let error = match save_issues(state, repo_id, claim_token, issues).await {
        Err(JobFailure::Retry(error)) if issues.len() > 1 => error,
        saved => return saved,
    };
    tracing::warn!(repo_id, %error, "saving these GitHub issues one at a time");
    let mut saved = Ok(());
    for issue in issues {
        match save_issues(state, repo_id, claim_token, slice::from_ref(issue)).await {
            Err(failure @ JobFailure::Retry(_)) => saved = saved.and(Err(failure)),
            alone => alone?,
        }
    }
    saved
}

async fn save_issues(
    state: &AppState,
    repo_id: &str,
    claim_token: &str,
    issues: &[(GitHubIssue, Vec<GitHubIssueComment>)],
) -> Result<(), JobFailure> {
    let now_unix = unix_now()?;
    let issues = issues
        .iter()
        .map(|(issue, comments)| {
            Ok(GitHubIssueToImport {
                issue: issue.clone(),
                comments: comments.clone(),
                request_id: generate_prefixed_id("req")?,
                started_event_id: generate_prefixed_id("event_request_started")?,
            })
        })
        .collect::<Result<_, ApiError>>()?;
    let skipped = state
        .metadata
        .requests()
        .import_github_issues(ImportGitHubIssuesCommand {
            repo_id: repo_id.to_string(),
            claim_token: claim_token.to_string(),
            issues,
            now_unix,
            lease_until_unix: now_unix.saturating_add(LEASE_SECS),
        })
        .await?
        .ok_or(JobFailure::Stale)?;
    for SkippedGitHubIssue { number, reason } in skipped {
        tracing::warn!(
            repo_id,
            issue_number = number,
            reason,
            "skipping a GitHub issue Scope cannot import"
        );
    }
    Ok(())
}

fn github_failure(error: ApiError) -> JobFailure {
    match error.retry_at_unix() {
        Some(_) => error.into(),
        None => JobFailure::Retry(error.into_operator_diagnostic()),
    }
}
