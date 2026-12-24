use super::current_main_oid_for_context;
use crate::http::request_state::MainCheckTarget;
use crate::{
    error::ApiError,
    http::responses::{RequestGateOutcomes, RequestListItemFacts, RequestMains},
    state::AppState,
    use_cases::{
        github::review_bot_statuses::reviews_outcomes,
        request_checks::{GatedHead, RequestChecksHeadSummary, checks_summaries},
        request_diff_stats::readable_request_diff_stats,
    },
};
use scope_api_contract::RequestCheckTriageResponse;
use scope_domain::{
    github::connection::GitHubRepositoryVisibility,
    repository::access::RepositoryAccessContext,
    requests::{
        DiffStat, RequestCheckReviewer, RequestChecksOutcome, RequestMainCheck,
        RequestReviewsOutcome, RequestStackParent, RequestViewMains,
    },
    views::ViewId,
};
use scope_postgres::db::RequestListRow;
use std::collections::{BTreeMap, HashMap};

pub(crate) struct RequestListReads {
    current_main_oid: Option<String>,
    view_mains: RequestViewMains,
    checks: HashMap<String, RequestChecksHeadSummary>,
    public_github: bool,
    reviews: HashMap<String, RequestReviewsOutcome>,
    parents: BTreeMap<String, RequestStackParent>,
    main_checks: HashMap<String, RequestMainCheck>,
    diff_stats: BTreeMap<String, DiffStat>,
}

impl RequestListReads {
    pub(crate) async fn load(
        state: &AppState,
        repo: &RepositoryAccessContext,
        viewer_user_id: Option<&str>,
        rows: &[RequestListRow],
    ) -> Result<Self, ApiError> {
        let heads = rows
            .iter()
            .filter_map(GatedHead::of_row)
            .collect::<Vec<_>>();
        let request_ids = rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
        let may_review_checks = RequestCheckReviewer::may_review(&repo.access, &repo.views);
        let requests = state.metadata.requests();
        let (current_main_oid, view_mains, checks, public_github, reviews, parents, diff_stats) = tokio::try_join!(
            async {
                if rows.is_empty() {
                    Ok::<_, ApiError>(None)
                } else {
                    current_main_oid_for_context(state, repo).await
                }
            },
            async { Ok::<_, ApiError>(requests.request_view_mains(&repo.record.id).await?) },
            checks_summaries(state, &repo.record.id, &heads),
            async {
                if heads.is_empty() || !may_review_checks {
                    return Ok::<_, ApiError>(false);
                }
                Ok(state
                    .metadata
                    .repositories()
                    .github_connection(&repo.record.id)
                    .await?
                    .is_some_and(|connection| {
                        connection.is_connected()
                            && connection.visibility != GitHubRepositoryVisibility::Private
                    }))
            },
            reviews_outcomes(state, &repo.record.id, &repo.views, &heads),
            async {
                Ok::<_, ApiError>(
                    requests
                        .request_stack_parents(repo, viewer_user_id, rows)
                        .await?,
                )
            },
            readable_request_diff_stats(state, repo, &request_ids),
        )?;
        let mut reads = Self {
            main_checks: HashMap::new(),
            current_main_oid,
            view_mains,
            checks,
            public_github,
            reviews,
            parents,
            diff_stats,
        };
        let targets = rows
            .iter()
            .filter(|row| row.viewer_reads_change)
            .filter_map(|row| {
                MainCheckTarget::new(
                    repo,
                    &row.id,
                    row.change.as_ref(),
                    super::request_list_row_subject(row, &reads.view_mains),
                )
            })
            .collect();
        reads.main_checks =
            MainCheckTarget::check_all(state, repo, reads.current_main_oid.as_deref(), targets)
                .await;
        Ok(reads)
    }

    pub(crate) fn mains(&self, request_id: &str) -> RequestMains<'_> {
        RequestMains {
            viewer_main_oid: self.current_main_oid.as_deref(),
            view_mains: &self.view_mains,
            check: self
                .main_checks
                .get(request_id)
                .unwrap_or(&RequestMainCheck::NotNeeded),
        }
    }

    fn outcomes(&self, request_id: &str) -> RequestGateOutcomes {
        RequestGateOutcomes {
            checks: self
                .checks
                .get(request_id)
                .map(|summary| summary.outcome)
                .unwrap_or(RequestChecksOutcome::NotEvaluated),
            reviews: self
                .reviews
                .get(request_id)
                .copied()
                .unwrap_or(RequestReviewsOutcome::Clear),
        }
    }

    pub(crate) fn check_triage(
        &self,
        request_id: &str,
        request_view: &ViewId,
        repo: &RepositoryAccessContext,
    ) -> Option<RequestCheckTriageResponse> {
        if !RequestCheckReviewer::may_review(&repo.access, &repo.views) {
            return None;
        }
        let summary = self.checks.get(request_id)?;
        if !summary.awaiting_approval {
            return None;
        }
        Some(RequestCheckTriageResponse {
            can_approve: true,
            changes_github_workflows: summary.asks_github
                && summary.changes_github_workflows.unwrap_or(true),
            changes_build_scripts: summary.asks_github
                && summary.changes_build_scripts.unwrap_or(true),
            private_request_on_public_github: repo.views.anyone() != Some(request_view)
                && self.public_github,
        })
    }

    pub(crate) fn take_facts(&mut self, row: &mut RequestListRow) -> RequestListItemFacts {
        let request_id = row.id.as_str();
        if let Some(check) = self.main_checks.get(request_id)
            && let Some(change) = &mut row.change
        {
            change.apply_main_check(check);
        }
        RequestListItemFacts {
            outcomes: self.outcomes(request_id),
            parent: self.parents.remove(request_id),
            diff_stat: self.diff_stats.remove(request_id),
        }
    }
}
