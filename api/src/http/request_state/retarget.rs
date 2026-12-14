use crate::{error::ApiError, http::responses::RequestGateOutcomes, state::AppState};
use futures_util::{StreamExt as _, stream};
use scope_domain::{
    repository::access::RepositoryAccessContext,
    requests::{
        RequestChange, RequestMergeSubject, RequestStackStatus, RequestViewer,
        request_list_mergeability,
    },
    views::ViewId,
};
use scope_postgres::db::RequestStateSnapshot;
use std::{
    collections::{HashMap, VecDeque},
    sync::Mutex,
};

#[derive(PartialEq, Eq)]
pub(crate) struct Retarget {
    request_id: String,
    base_version: u64,
    head: String,
    view: ViewId,
}

#[derive(PartialEq, Eq)]
struct CacheKey {
    incarnation: String,
    policy: String,
    main: Option<String>,
    revision_id: String,
    child: Retarget,
}

#[derive(Default)]
pub(crate) struct RetargetCache(Mutex<VecDeque<(CacheKey, RequestStackStatus)>>);

impl Retarget {
    pub(crate) fn for_snapshot(snapshot: &RequestStateSnapshot) -> Option<Self> {
        let request = &snapshot.request;
        Self::candidate(
            &snapshot.repository,
            &request.id,
            request.change.as_ref(),
            RequestMergeSubject::new(request, &snapshot.view_mains),
            &super::viewer(snapshot),
            RequestGateOutcomes {
                checks: snapshot.checks_outcome(),
                reviews: snapshot.reviews_outcome(),
            },
        )
    }

    pub(crate) fn candidate(
        repo: &RepositoryAccessContext,
        id: &str,
        change: Option<&RequestChange>,
        subject: RequestMergeSubject<'_>,
        viewer: &RequestViewer<'_>,
        outcomes: RequestGateOutcomes,
    ) -> Option<Self> {
        let change = change?;
        if change.base_version <= 1
            || change.base.parent_request_id().is_some()
            || !request_list_mergeability(
                subject,
                viewer,
                &repo.views,
                outcomes.checks,
                outcomes.reviews,
                repo.record.lifecycle_state,
            )
            .is_ready()
        {
            return None;
        }
        Some(Self {
            request_id: id.to_owned(),
            base_version: change.base_version,
            head: change.head_oid.clone(),
            view: subject.view.clone(),
        })
    }

    pub(crate) async fn statuses(
        state: &AppState,
        repo: &RepositoryAccessContext,
        main: Option<&str>,
        candidates: Vec<Self>,
    ) -> HashMap<String, RequestStackStatus> {
        if candidates.is_empty() {
            return HashMap::new();
        }
        let heads = candidates
            .iter()
            .map(|child| {
                (
                    child.request_id.clone(),
                    child.head.clone(),
                    child.base_version,
                )
            })
            .collect();
        let revisions = match state
            .metadata
            .requests()
            .retarget_revisions(&repo.record.id, heads)
            .await
        {
            Ok(revisions) => revisions,
            Err(error) => {
                tracing::warn!(error = %ApiError::from(error).operator_diagnostic(), "could not check revision bases");
                Default::default()
            }
        };
        let mut statuses = HashMap::new();
        let mut children = HashMap::new();
        for child in candidates {
            match revisions.get(&child.request_id) {
                Some(Some(revision)) => {
                    children.insert(revision.clone(), child);
                }
                Some(None) => {}
                None => {
                    statuses.insert(child.request_id, RequestStackStatus::NeedsMainUpdate);
                }
            }
        }
        Self::verify(state, repo, main, children, &mut statuses).await;
        statuses
    }

    async fn verify(
        state: &AppState,
        repo: &RepositoryAccessContext,
        main: Option<&str>,
        children: HashMap<String, Self>,
        statuses: &mut HashMap<String, RequestStackStatus>,
    ) {
        if children.is_empty() {
            return;
        }
        let (config, zones) = match state
            .metadata
            .repositories()
            .retarget_main(repo, main)
            .await
        {
            Ok(inputs) => inputs,
            Err(error) => {
                tracing::warn!(error = %ApiError::from(error).operator_diagnostic(), "could not verify repository main");
                statuses.extend(
                    children
                        .into_values()
                        .map(|child| (child.request_id, RequestStackStatus::NeedsMainUpdate)),
                );
                return;
            }
        };
        let policy = scope_vcs::policy_digest(&config);
        let mut checks = stream::iter(children)
            .map(|(revision_id, child)| {
                let key = CacheKey {
                    incarnation: repo.record.incarnation_id.clone(),
                    main: main.map(str::to_owned),
                    policy: policy.clone(),
                    revision_id,
                    child,
                };
                key.status(state, repo, &config, &zones)
            })
            .buffer_unordered(4);
        while let Some((id, status)) = checks.next().await {
            statuses.insert(id, status);
        }
    }
}

impl CacheKey {
    async fn status(
        self,
        state: &AppState,
        repo: &RepositoryAccessContext,
        config: &scope_domain::repo_config::RepoConfig,
        zones: &scope_postgres::db::NativeZoneSeqs,
    ) -> (String, RequestStackStatus) {
        let id = self.child.request_id.clone();
        if let Ok(cache) = state.retargets.0.lock()
            && let Some((_, status)) = cache.iter().find(|(key, _)| key == &self)
        {
            return (id, *status);
        }
        let result = crate::vcs::retargeted_child_conflicts(
            state,
            &repo.record,
            config,
            &self.child.view,
            zones,
            (&id, &self.revision_id, &self.child.head),
        )
        .await;
        let status = match result {
            Ok(true) => RequestStackStatus::IntegrationConflict,
            Ok(false) => RequestStackStatus::Main,
            Err(error) => {
                tracing::warn!(request_id = id, error = %error.operator_diagnostic(), "could not verify stacked request against main");
                return (id, RequestStackStatus::NeedsMainUpdate);
            }
        };
        if let Ok(mut cache) = state.retargets.0.lock() {
            cache.retain(|(key, _)| key != &self);
            cache.push_front((self, status));
            cache.truncate(256);
        }
        (id, status)
    }
}

pub(super) async fn check(
    state: &AppState,
    snapshot: &mut RequestStateSnapshot,
) -> Result<(), ApiError> {
    let Some(revision) = &snapshot.revision else {
        return Ok(());
    };
    if revision.base.parent_request_id().is_none() {
        return Ok(());
    }
    let request = &snapshot.request;
    let Some(child) = Retarget::for_snapshot(snapshot) else {
        return Ok(());
    };
    let mut statuses = HashMap::new();
    Retarget::verify(
        state,
        &snapshot.repository,
        snapshot.current_main_oid.as_deref(),
        HashMap::from([(revision.id.clone(), child)]),
        &mut statuses,
    )
    .await;
    snapshot.request.change_mut()?.stack_status = statuses[&request.id];
    Ok(())
}
