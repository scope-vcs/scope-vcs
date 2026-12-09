use crate::after_commit::{AfterCommit, Wakeup};
use crate::background_work::{BackgroundLoop, BackgroundWork, Cadence, Readiness};
use crate::use_cases::request_checks::GatedHead;
use crate::{
    error::ApiError, github::pull_requests::PullRequestCallError, persistence::unix_now,
    state::AppState, use_cases::github::review_imports::queue_missed_thread_resolutions,
};
use scope_domain::{
    requests::{
        GitHubReviewBotStatus, GitHubReviewImportSubject, ImportedReviews, RequestBotReviews,
        RequestReviewsOutcome, github_review_bot_statuses, github_reviews_awaiting_import,
        request_reviews_outcome,
    },
    views::Views,
};
use scope_postgres::db::{GitHubReviewBotReconcile, QueueGitHubReviewImport};
use std::{collections::HashMap, time::Duration};

const POLL_INTERVAL: Duration = Duration::from_secs(30);
const RECONCILE_EVERY_SECS: u64 = 3 * 60;
const LEASE_SECS: u64 = 5 * 60;
const BATCH_SIZE: u64 = 10;

pub(crate) async fn reconcile_due_review_bot_statuses(
    state: &AppState,
    now_unix: u64,
) -> Result<usize, ApiError> {
    let requests = state.metadata.requests();
    let due = requests
        .claim_due_github_review_bot_reconciles(
            now_unix,
            now_unix.saturating_add(LEASE_SECS),
            BATCH_SIZE,
        )
        .await?;
    let claimed = due.len();
    for reconcile in due {
        if let Err(error) = queue_missed_thread_resolutions(state, &reconcile).await {
            tracing::warn!(
                request_id = reconcile.request_id,
                error = %error.operator_diagnostic(),
                "reading review thread resolutions from GitHub failed"
            );
        }
        let next_at_unix = now_unix.saturating_add(RECONCILE_EVERY_SECS);
        let (statuses, next_at_unix) = match read_statuses(state, &reconcile, now_unix).await {
            Ok(statuses) => (statuses, next_at_unix),
            Err(PullRequestCallError::RateLimited { retry_at_unix }) => (None, retry_at_unix),
            Err(error) => {
                tracing::warn!(
                    request_id = reconcile.request_id,
                    error = ?error,
                    "reading review bot progress from GitHub failed"
                );
                (None, next_at_unix)
            }
        };
        if requests
            .finish_github_review_bot_reconcile(
                &reconcile,
                statuses.as_deref(),
                next_at_unix,
                unix_now()?,
            )
            .await?
        {
            publish_change(state, &reconcile).await;
        }
    }
    Ok(claimed)
}

async fn read_statuses(
    state: &AppState,
    reconcile: &GitHubReviewBotReconcile,
    now_unix: u64,
) -> Result<Option<Vec<GitHubReviewBotStatus>>, PullRequestCallError> {
    let Some(app) = state.github.clone() else {
        return Ok(None);
    };
    let Some(request) = state
        .metadata
        .requests()
        .request_by_id(&reconcile.request_id)
        .await
        .map_err(ApiError::from)?
        .filter(|request| request.repo_id == reconcile.repo_id)
    else {
        return Ok(None);
    };
    let Some(scope_head) = request.head_oid() else {
        return Ok(None);
    };
    let github_head = state
        .metadata
        .requests()
        .request_check_evaluation(&request.id, scope_head)
        .await
        .map_err(ApiError::from)?
        .filter(|evaluation| !evaluation.tests_check_commit())
        .map_or_else(
            || scope_head.to_string(),
            |evaluation| evaluation.tested_oid,
        );
    let head_oid = github_head.as_str();
    let reviews = state
        .metadata
        .requests()
        .request_bot_reviews(&reconcile.repo_id, std::slice::from_ref(&request.id))
        .await
        .map_err(ApiError::from)?
        .remove(&request.id)
        .unwrap_or_default();
    let head_delivered_at_unix = state
        .metadata
        .requests()
        .github_head_delivered_at(&request.id, scope_head)
        .await
        .map_err(ApiError::from)?;
    let imported_review_ids = state
        .metadata
        .requests()
        .imported_github_review_ids(&request.id)
        .await
        .map_err(ApiError::from)?;
    let signals = app
        .review_bot_signals(
            reconcile.installation_id,
            &reconcile.github_full_name,
            reconcile.number,
            head_delivered_at_unix,
        )
        .await?;
    for review_id in
        github_reviews_awaiting_import(&reviews.bots, &signals, head_oid, &imported_review_ids)
    {
        queue_review_import(state, reconcile, review_id).await?;
    }
    let statuses = github_review_bot_statuses(
        &reviews.bots,
        &signals,
        head_oid,
        head_delivered_at_unix,
        ImportedReviews {
            review_ids: &imported_review_ids,
            open_finding_authors: &reviews.open_finding_authors,
        },
        reconcile.review_request.as_ref(),
        now_unix,
    );
    Ok(Some(
        statuses
            .into_iter()
            .map(|status| GitHubReviewBotStatus {
                head_oid: scope_head.to_string(),
                ..status
            })
            .collect(),
    ))
}

async fn queue_review_import(
    state: &AppState,
    reconcile: &GitHubReviewBotReconcile,
    review_id: u64,
) -> Result<(), ApiError> {
    state
        .metadata
        .requests()
        .queue_github_review_import(
            &QueueGitHubReviewImport {
                request_id: reconcile.request_id.clone(),
                repo_id: reconcile.repo_id.clone(),
                github_repository_id: reconcile.github_repository_id,
                pull_number: reconcile.number,
                subject: GitHubReviewImportSubject::Review { review_id },
            },
            &[],
            unix_now()?,
        )
        .await?;
    state.after_commit([AfterCommit::Wake(Wakeup::GitHubReviewImports)]);
    Ok(())
}

async fn publish_change(state: &AppState, reconcile: &GitHubReviewBotReconcile) {
    state.after_commit([AfterCommit::Wake(Wakeup::AutoMerge)]);
    match state.repository_incarnation(&reconcile.repo_id).await {
        Ok(Some(incarnation)) => {
            state
                .after_commit_request_state(&incarnation, &reconcile.request_id)
                .await;
        }
        Ok(None) => {}
        Err(error) => tracing::warn!(
            request_id = reconcile.request_id,
            error = %error.operator_diagnostic(),
            "could not announce review bot progress"
        ),
    }
}

#[tracing::instrument(skip_all)]
pub(crate) async fn reviews_outcomes(
    state: &AppState,
    repo_id: &str,
    views: &Views,
    heads: &[GatedHead<'_>],
) -> Result<HashMap<String, RequestReviewsOutcome>, ApiError> {
    let reviews = state
        .metadata
        .requests()
        .request_bot_reviews(
            repo_id,
            &heads
                .iter()
                .map(|head| head.request_id.to_string())
                .collect::<Vec<_>>(),
        )
        .await?;
    Ok(outcomes_by_request(heads, views, &reviews))
}

fn outcomes_by_request(
    heads: &[GatedHead<'_>],
    views: &Views,
    reviews: &HashMap<String, RequestBotReviews>,
) -> HashMap<String, RequestReviewsOutcome> {
    heads
        .iter()
        .map(|head| {
            let outcome = reviews
                .get(head.request_id)
                .map_or(RequestReviewsOutcome::Clear, |reviews| {
                    request_reviews_outcome(head.view, head.head_oid, views, reviews)
                });
            (head.request_id.to_string(), outcome)
        })
        .collect()
}

pub(crate) async fn note_review_bot_activity(
    state: &AppState,
    github_repository_id: u64,
    number: u64,
) -> Result<(), ApiError> {
    if state
        .metadata
        .requests()
        .requeue_github_review_bot_reconcile(github_repository_id, number, unix_now()?)
        .await?
    {
        state.after_commit([AfterCommit::Wake(Wakeup::GitHubReviewBotStatuses)]);
    }
    Ok(())
}

impl BackgroundWork {
    pub(crate) fn start_github_review_bot_statuses(&mut self) {
        self.spawn(
            BackgroundLoop {
                name: "GitHub review bot status pass",
                cadence: Cadence::AfterPass {
                    delay: POLL_INTERVAL,
                    wakeup: Some(Wakeup::GitHubReviewBotStatuses),
                },
                readiness: Readiness::SchemaRequired,
            },
            |state| async move { reconcile_due_review_bot_statuses(&state, unix_now()?).await },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scope_domain::github::review_bots::{GitHubBotLogin, GitHubReviewBot};

    #[test]
    fn a_request_asked_about_twice_keeps_the_outcome_of_its_reviews() {
        let views = Views::builtin();
        let head = GatedHead {
            request_id: "req_fix",
            view: views.full(),
            head_oid: "head",
        };
        let reviews = HashMap::from([(
            "req_fix".to_string(),
            RequestBotReviews {
                bots: vec![GitHubReviewBot {
                    login: GitHubBotLogin::parse("greptile-apps[bot]").unwrap(),
                    required: true,
                }],
                pull_requests_open: true,
                ..RequestBotReviews::default()
            },
        )]);
        assert_eq!(
            outcomes_by_request(&[head, head], &views, &reviews)["req_fix"],
            RequestReviewsOutcome::Pending
        );
    }
}
