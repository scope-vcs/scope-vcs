use super::current_main_oid_for_context;
use crate::{
    error::ApiError,
    http::responses::{RequestGateOutcomes, RequestListItemFacts, RequestMains},
    state::AppState,
    use_cases::{
        github::review_bot_statuses::reviews_outcomes,
        request_checks::{GatedHead, checks_outcomes},
        request_diff_stats::readable_request_diff_stats,
    },
};
use scope_domain::{
    repository::access::RepositoryAccessContext,
    requests::{
        DiffStat, RequestChecksOutcome, RequestReviewsOutcome, RequestStackParent, RequestViewMains,
    },
};
use scope_postgres::db::RequestListRow;
use std::collections::{BTreeMap, HashMap};

pub(crate) struct RequestListReads {
    current_main_oid: Option<String>,
    view_mains: RequestViewMains,
    checks: HashMap<String, RequestChecksOutcome>,
    reviews: HashMap<String, RequestReviewsOutcome>,
    parents: BTreeMap<String, RequestStackParent>,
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
        let requests = state.metadata.requests();
        let (current_main_oid, view_mains, checks, reviews, parents, diff_stats) = tokio::try_join!(
            async {
                if rows.is_empty() {
                    Ok::<_, ApiError>(None)
                } else {
                    current_main_oid_for_context(state, repo).await
                }
            },
            async { Ok::<_, ApiError>(requests.request_view_mains(&repo.record.id).await?) },
            checks_outcomes(state, &repo.record.id, &heads),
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
        Ok(Self {
            current_main_oid,
            view_mains,
            checks,
            reviews,
            parents,
            diff_stats,
        })
    }

    pub(crate) fn mains(&self) -> RequestMains<'_> {
        RequestMains {
            viewer_main_oid: self.current_main_oid.as_deref(),
            view_mains: &self.view_mains,
        }
    }

    pub(crate) fn take_facts(&mut self, request_id: &str) -> RequestListItemFacts {
        RequestListItemFacts {
            outcomes: RequestGateOutcomes {
                checks: self
                    .checks
                    .get(request_id)
                    .copied()
                    .unwrap_or(RequestChecksOutcome::NotEvaluated),
                reviews: self
                    .reviews
                    .get(request_id)
                    .copied()
                    .unwrap_or(RequestReviewsOutcome::Clear),
            },
            parent: self.parents.remove(request_id),
            diff_stat: self.diff_stats.remove(request_id),
        }
    }
}
