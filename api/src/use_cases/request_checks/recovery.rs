use super::{checks_view, warn_evaluation_failed};
use crate::{after_commit::AfterCommit, error::ApiError, state::AppState};
use scope_domain::{
    repository::RepoRecord,
    requests::{Request, RequestCheckEvaluation, changes_build_scripts, changes_github_workflows},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

#[derive(Clone, Default)]
pub(crate) struct RequestCheckRecoveryCursor {
    after_id: Option<String>,
}

const RECOVERY_BATCH_SIZE: u64 = 8;

pub(crate) async fn reconcile_request_checks_once(
    state: &AppState,
    cursor: &mut RequestCheckRecoveryCursor,
) -> Result<usize, ApiError> {
    let store = state.metadata.requests();
    let mut requests = store
        .requests_needing_check_recovery(cursor.after_id.as_deref(), RECOVERY_BATCH_SIZE)
        .await?;
    if requests.is_empty() && cursor.after_id.take().is_some() {
        requests = store
            .requests_needing_check_recovery(None, RECOVERY_BATCH_SIZE)
            .await?;
    }
    cursor.after_id = requests.last().map(|request| request.id.clone());
    let mut recovered = 0;
    for request in requests {
        let attempt = async {
            let Some(repo) = state
                .metadata
                .repositories()
                .repository_record(&request.repo_id)
                .await?
            else {
                return Ok(false);
            };
            let view = checks_view(state, &repo, &request).await?;
            if let Some(evaluation) = view.evaluation.as_ref().filter(|evaluation| {
                evaluation.asks_github()
                    && (evaluation.changes_github_workflows.is_none()
                        || evaluation.changes_build_scripts.is_none())
            }) {
                let risks = check_risk_changes(state, &request, evaluation).await?;
                if state
                    .metadata
                    .requests()
                    .record_request_check_risk_changes(
                        &repo.incarnation(),
                        &request,
                        risks.workflows,
                        risks.build_scripts,
                    )
                    .await?
                {
                    state.after_commit([AfterCommit::request_state(&repo.incarnation(), &request)]);
                }
            }
            Ok::<_, ApiError>(view.evaluation.is_some())
        }
        .await;
        match attempt {
            Ok(true) => recovered += 1,
            Ok(false) => {}
            Err(error) => warn_evaluation_failed(&request, &error),
        }
    }
    Ok(recovered)
}

type Key = (String, String, String);
type Slot = Arc<tokio::sync::Mutex<()>>;

#[derive(Default)]
pub(crate) struct CheckRefreshes(Mutex<HashMap<Key, Slot>>);

impl CheckRefreshes {
    pub(super) fn slot(&self, repo: &RepoRecord, request: &Request) -> Slot {
        let head_oid = request.head_oid().unwrap_or_default().to_string();
        let key = (repo.id.clone(), request.id.clone(), head_oid);
        let mut slots = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        slots.retain(|_, slot| Arc::strong_count(slot) > 1);
        slots.entry(key).or_default().clone()
    }

    #[cfg(test)]
    pub(crate) async fn settled(&self) {
        let slots = {
            let slots = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            slots.values().cloned().collect::<Vec<_>>()
        };
        for slot in slots {
            drop(slot.lock().await);
        }
    }
}

pub(super) struct CheckRiskChanges {
    pub(super) workflows: bool,
    pub(super) build_scripts: bool,
}

pub(super) async fn check_risk_changes(
    state: &AppState,
    request: &Request,
    evaluation: &RequestCheckEvaluation,
) -> Result<CheckRiskChanges, ApiError> {
    if request.head_oid().is_none() {
        return Ok(CheckRiskChanges {
            workflows: true,
            build_scripts: true,
        });
    }
    let Some(revision) = state
        .metadata
        .native_vcs()
        .request_revision(&request.id, &evaluation.revision_id)
        .await?
    else {
        return Ok(CheckRiskChanges {
            workflows: true,
            build_scripts: true,
        });
    };
    let tree = revision.tree_ops();
    let paths: Vec<&str> = tree
        .values()
        .flatten()
        .map(|op| op.path().as_str())
        .collect();
    Ok(CheckRiskChanges {
        workflows: changes_github_workflows(paths.iter().copied()),
        build_scripts: changes_build_scripts(paths.iter().copied()),
    })
}
