use super::current_main_oid_for_context;
use crate::http::request_state::Retarget;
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
        DiffStat, RequestChecksOutcome, RequestReviewsOutcome, RequestStackParent,
        RequestStackStatus, RequestViewMains, RequestViewer,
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
    retargets: HashMap<String, RequestStackStatus>,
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
        let mut reads = Self {
            retargets: HashMap::new(),
            current_main_oid,
            view_mains,
            checks,
            reviews,
            parents,
            diff_stats,
        };
        let viewer = RequestViewer::new(repo.access.clone(), viewer_user_id, false);
        let candidates = rows
            .iter()
            .filter(|row| row.viewer_reads_change)
            .filter_map(|row| {
                Retarget::candidate(
                    repo,
                    &row.id,
                    row.change.as_ref(),
                    super::request_list_row_subject(row, &reads.view_mains),
                    &viewer,
                    reads.outcomes(&row.id),
                )
            })
            .collect();
        reads.retargets =
            Retarget::statuses(state, repo, reads.current_main_oid.as_deref(), candidates).await;
        Ok(reads)
    }

    pub(crate) fn mains(&self) -> RequestMains<'_> {
        RequestMains {
            viewer_main_oid: self.current_main_oid.as_deref(),
            view_mains: &self.view_mains,
        }
    }

    fn outcomes(&self, request_id: &str) -> RequestGateOutcomes {
        RequestGateOutcomes {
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
        }
    }

    pub(crate) fn take_facts(&mut self, row: &mut RequestListRow) -> RequestListItemFacts {
        let request_id = row.id.as_str();
        if let Some(status) = self.retargets.get(request_id).copied()
            && let Some(change) = &mut row.change
        {
            change.stack_status = status;
        }
        RequestListItemFacts {
            outcomes: self.outcomes(request_id),
            parent: self.parents.remove(request_id),
            diff_stat: self.diff_stats.remove(request_id),
        }
    }
}
