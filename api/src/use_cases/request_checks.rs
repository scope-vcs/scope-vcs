use crate::after_commit::{AfterCommit, Wakeup};
use crate::{
    background_work::{BackgroundLoop, BackgroundWork, Cadence, Readiness},
    error::ApiError,
    git::repository_git::RepositoryGit,
    persistence::unix_now,
    state::AppState,
    use_cases::view_check_commits::view_tested_commit,
};
use scope_domain::{
    repository::{RepoRecord, RepositoryIncarnation, VcsBackend},
    requests::{
        GitHubCheckTarget, GitHubRequestChecks, GitHubTestedCommit, Request, RequestCheckContext,
        RequestCheckEvaluation, RequestCheckPlan, RequestCheckResults, RequestCheckReviewer,
        RequestChecksOutcome, RequestRevision, request_checks_outcome,
        request_head_awaits_evaluation,
    },
    views::{ViewId, Views},
};
use scope_postgres::db::{
    RebuildCheckCommitCommand, RecordRequestChecksCommand, RequestChecksMutation, RequestListRow,
};
use std::{collections::HashMap, future::Future, path::Path, time::Duration};

mod workflow_changes;

use workflow_changes::changes_github_workflow_files;

const CHECK_RECOVERY_INTERVAL: Duration = Duration::from_secs(30);

struct RequestCheckSource<'a> {
    request: &'a Request,
    revision: &'a RequestRevision,
    staging_repo: Option<&'a Path>,
}

pub(crate) struct RequestChecksView {
    pub(crate) evaluation: Option<RequestCheckEvaluation>,
    pub(crate) results: RequestCheckResults,
    pub(crate) outcome: RequestChecksOutcome,
}

pub(crate) async fn checks_view(
    state: &AppState,
    repo: &RepoRecord,
    request: &Request,
) -> Result<RequestChecksView, ApiError> {
    let view = recorded_checks_view(state, request).await?;
    if let Some(evaluation) = view.evaluation.as_ref().filter(|evaluation| {
        !request.is_terminal()
            && repo.vcs_backend != VcsBackend::Native
            && evaluation.needs_new_check_commit(view.results.canonical_main_oid.as_deref())
    }) {
        let git = RepositoryGit::load(state, &repo.incarnation()).await?;
        Box::pin(renew_check_commit(
            state,
            &git,
            request,
            &evaluation.id,
            &evaluation.tested_oid,
        ))
        .await?;
        return recorded_checks_view(state, request).await;
    }
    if !request_head_awaits_evaluation(request, view.outcome) {
        return Ok(view);
    }
    match evaluate_saved_head(state, repo, request).await? {
        Some(mutation) => {
            publish_request_checks_change(state, &repo.incarnation(), &mutation).await;
            recorded_checks_view(state, request).await
        }
        None => Ok(view),
    }
}

pub(crate) async fn recorded_checks_view(
    state: &AppState,
    request: &Request,
) -> Result<RequestChecksView, ApiError> {
    let evaluation = match request.head_oid() {
        Some(head_oid) => {
            state
                .metadata
                .requests()
                .request_check_evaluation(&request.id, head_oid)
                .await?
        }
        None => None,
    };
    let results = state
        .metadata
        .requests()
        .request_check_results(&request.repo_id, evaluation.as_slice())
        .await?;
    let outcome = request
        .head_oid()
        .map_or(RequestChecksOutcome::NotEvaluated, |head_oid| {
            request_checks_outcome(&request.id, head_oid, evaluation.as_ref(), &results)
        });
    Ok(RequestChecksView {
        evaluation,
        results,
        outcome,
    })
}

async fn evaluate_saved_head(
    state: &AppState,
    repo: &RepoRecord,
    request: &Request,
) -> Result<Option<RequestChecksMutation>, ApiError> {
    let Some(revision) = state
        .metadata
        .requests()
        .latest_request_revision(&request.id)
        .await?
        .filter(|revision| request.head_oid() == Some(revision.new_head_oid.as_str()))
    else {
        return Ok(None);
    };
    let pusher_access = match revision.actor_user_id.as_deref() {
        Some(pusher) => {
            state
                .metadata
                .repositories()
                .repository_read_access(&repo.owner_handle, &repo.name, Some(pusher))
                .await?
        }
        None => None,
    };
    let reviewing_pusher = pusher_access
        .as_ref()
        .and_then(|context| RequestCheckReviewer::for_actor(&context.access, &context.views));
    if repo.vcs_backend == VcsBackend::Native {
        let unavailable = async { Err(ApiError::conflict("native requests have no check commit")) };
        let views = state
            .metadata
            .repositories()
            .repository_views(&repo.incarnation(), repo.content_version)
            .await?;
        return Box::pin(evaluate_request_checks(
            state,
            &repo.incarnation(),
            RequestCheckSource {
                request,
                revision: &revision,
                staging_repo: None,
            },
            &views,
            reviewing_pusher,
            unavailable,
        ))
        .await
        .map(Some);
    }
    let git = RepositoryGit::load(state, &repo.incarnation()).await?;
    let views = &git.views(state).await?;
    let check_commit = Box::pin(view_tested_commit(state, &git, request, &revision));
    Box::pin(evaluate_request_checks(
        state,
        &git.incarnation,
        RequestCheckSource {
            request,
            revision: &revision,
            staging_repo: None,
        },
        views,
        reviewing_pusher,
        check_commit,
    ))
    .await
    .map(Some)
}

#[derive(Clone, Copy)]
pub(crate) struct GatedHead<'a> {
    pub(crate) request_id: &'a str,
    pub(crate) view: &'a ViewId,
    pub(crate) head_oid: &'a str,
}

impl<'a> GatedHead<'a> {
    pub(crate) fn of_row(row: &'a RequestListRow) -> Option<Self> {
        row.change.as_ref().map(|change| Self {
            request_id: &row.id,
            view: &row.view,
            head_oid: &change.head_oid,
        })
    }

    pub(crate) fn of_request(request: &'a Request) -> Option<Self> {
        request.head_oid().map(|head_oid| Self {
            request_id: &request.id,
            view: &request.view,
            head_oid,
        })
    }
}

#[tracing::instrument(skip_all)]
pub(crate) async fn checks_outcomes(
    state: &AppState,
    repo_id: &str,
    heads: &[GatedHead<'_>],
) -> Result<HashMap<String, RequestChecksOutcome>, ApiError> {
    let evaluations = state
        .metadata
        .requests()
        .request_check_evaluations(
            &heads
                .iter()
                .map(|head| (head.request_id.to_string(), head.head_oid.to_string()))
                .collect::<Vec<_>>(),
        )
        .await?;
    let results = state
        .metadata
        .requests()
        .request_check_results(repo_id, &evaluations)
        .await?;
    Ok(heads
        .iter()
        .map(|head| {
            let evaluation = evaluations
                .iter()
                .find(|evaluation| evaluation.request_id == head.request_id);
            (
                head.request_id.to_string(),
                request_checks_outcome(head.request_id, head.head_oid, evaluation, &results),
            )
        })
        .collect())
}

pub(crate) async fn best_effort_evaluate_request_checks(
    state: &AppState,
    git: &RepositoryGit,
    views: &Views,
    request: &Request,
    revision: &RequestRevision,
    reviewing_pusher: Option<RequestCheckReviewer>,
    staging_repo: &Path,
) {
    let check_commit = Box::pin(view_tested_commit(state, git, request, revision));
    let evaluated = evaluate_request_checks(
        state,
        &git.incarnation,
        RequestCheckSource {
            request,
            revision,
            staging_repo: Some(staging_repo),
        },
        views,
        reviewing_pusher,
        check_commit,
    )
    .await;
    match evaluated {
        Ok(mutation) => {
            publish_request_checks_change(state, &git.incarnation, &mutation).await;
        }
        Err(error) => warn_evaluation_failed(request, &error),
    }
}

pub(crate) async fn best_effort_evaluate_saved_head(
    state: &AppState,
    repo: &RepoRecord,
    request: &Request,
) {
    match evaluate_saved_head(state, repo, request).await {
        Ok(Some(mutation)) => {
            publish_request_checks_change(state, &repo.incarnation(), &mutation).await;
        }
        Ok(None) => {}
        Err(error) => warn_evaluation_failed(request, &error),
    }
}

async fn renew_check_commit(
    state: &AppState,
    git: &RepositoryGit,
    request: &Request,
    expected_evaluation_id: &str,
    replaced_tested_oid: &str,
) -> Result<Option<RequestChecksMutation>, ApiError> {
    let revision = state
        .metadata
        .requests()
        .request_revision_with_head(&request.id, &request.change()?.head_oid)
        .await?
        .ok_or_else(|| ApiError::conflict("request head has no saved revision"))?;
    let expected_canonical_main_oid = state
        .metadata
        .requests()
        .request_check_base(&request.repo_id)
        .await?;
    let tested = Box::pin(view_tested_commit(state, git, request, &revision)).await?;
    let mutation = state
        .metadata
        .requests()
        .rebuild_request_check_commit(RebuildCheckCommitCommand {
            repository_incarnation: git.incarnation.clone(),
            request_id: request.id.clone(),
            head_oid: request.change()?.head_oid.clone(),
            expected_evaluation_id: expected_evaluation_id.to_string(),
            replaced_tested_oid: replaced_tested_oid.to_string(),
            expected_canonical_main_oid,
            tested,
            now_unix: unix_now()?,
        })
        .await?;
    if let Some(mutation) = &mutation {
        publish_request_checks_change(state, &git.incarnation, mutation).await;
    }
    Ok(mutation)
}

pub(crate) fn renew_stale_check_commits_in_background(state: &AppState, owner: &str, name: &str) {
    let (state, owner, name) = (state.clone(), owner.to_string(), name.to_string());
    tokio::spawn(async move {
        let renewed = async {
            let repo = state
                .metadata
                .repositories()
                .repository_access(&owner, &name, None)
                .await?
                .ok_or_else(|| ApiError::not_found(format!("repo {owner}/{name} not found")))?
                .record;
            if repo.vcs_backend == VcsBackend::Native {
                return Ok(());
            }
            let requests = state
                .metadata
                .requests()
                .requests_needing_new_check_commit(&repo.id)
                .await?;
            if requests.is_empty() {
                return Ok(());
            }
            let git = RepositoryGit::load(&state, &repo.incarnation()).await?;
            for request in requests {
                let Some(head_oid) = request.head_oid() else {
                    continue;
                };
                let Some(evaluation) = state
                    .metadata
                    .requests()
                    .request_check_evaluation(&request.id, head_oid)
                    .await?
                else {
                    continue;
                };
                if let Err(error) = renew_check_commit(
                    &state,
                    &git,
                    &request,
                    &evaluation.id,
                    &evaluation.tested_oid,
                )
                .await
                {
                    tracing::warn!(
                        request_id = request.id,
                        error = %error.operator_diagnostic(),
                        "renewing a request's check commit failed"
                    );
                }
            }
            Ok::<_, ApiError>(())
        };
        if let Err(error) = renewed.await {
            tracing::warn!(
                owner,
                repo = name,
                error = %error.operator_diagnostic(),
                "renewing check commits after private main moved failed"
            );
        }
    });
}

fn warn_evaluation_failed(request: &Request, error: &ApiError) {
    tracing::warn!(
        request_id = request.id,
        head_oid = request.head_oid(),
        error = %error.operator_diagnostic(),
        "evaluating the checks for a request head failed"
    );
}

async fn evaluate_request_checks(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    source: RequestCheckSource<'_>,
    views: &Views,
    reviewing_pusher: Option<RequestCheckReviewer>,
    check_commit: impl Future<Output = Result<GitHubTestedCommit, ApiError>>,
) -> Result<RequestChecksMutation, ApiError> {
    let RequestCheckSource {
        request,
        revision,
        staging_repo,
    } = source;
    let repositories = state.metadata.repositories();
    let repo = repositories
        .repository_record(&request.repo_id)
        .await?
        .ok_or_else(|| ApiError::not_found("repo not found"))?;
    let connection = match repo.vcs_backend {
        VcsBackend::Native => None,
        _ => repositories.github_connection(&request.repo_id).await?,
    };
    if repo.incarnation() != *incarnation {
        return Err(ApiError::conflict("repository changed while evaluating CI"));
    }
    let expected_canonical_main_oid = state
        .metadata
        .requests()
        .request_check_base(&request.repo_id)
        .await?;
    let context = RequestCheckContext::for_revision(request, revision)?;
    let now_unix = unix_now()?;
    let mut plan = match connection {
        Some(connection) => {
            let required = repositories
                .github_required_checks(&request.repo_id)
                .await?;
            let tested = match GitHubCheckTarget::for_request(request, views) {
                GitHubCheckTarget::Head => GitHubTestedCommit::Head,
                GitHubCheckTarget::CheckCommit => check_commit.await?,
            };
            RequestCheckPlan::evaluate_github(
                request,
                &context,
                views,
                GitHubRequestChecks {
                    github_repository_id: connection.github_repository_id,
                    tested,
                    required_check_names: &required,
                },
                reviewing_pusher,
                now_unix,
            )?
        }
        None => RequestCheckPlan::without_github(request, &context, now_unix)?,
    };
    if plan.evaluation.asks_github() {
        plan.evaluation.changes_github_workflows = match changes_github_workflow_files(
            state,
            &repo,
            request,
            &plan.evaluation,
            views,
            staging_repo,
        )
        .await
        {
            Ok(changed) => Some(changed),
            Err(error) => {
                tracing::warn!(
                    request_id = request.id,
                    error = %error.operator_diagnostic(),
                    "could not read whether a request changes GitHub workflows"
                );
                None
            }
        };
    }
    state
        .metadata
        .requests()
        .record_request_checks(RecordRequestChecksCommand {
            repository_incarnation: incarnation.clone(),
            expected_canonical_main_oid,
            evaluation: plan.evaluation,
            push_to_github: plan.push_to_github,
        })
        .await
        .map_err(Into::into)
}

pub(crate) async fn approve(
    state: &AppState,
    repo: &RepoRecord,
    request: &Request,
    actor_user_id: &str,
    reviewed_head_oid: &str,
) -> Result<RequestChecksMutation, ApiError> {
    checks_view(state, repo, request).await?;
    Ok(state
        .metadata
        .requests()
        .approve_request_checks(scope_postgres::db::ApproveRequestChecksCommand {
            request_id: request.id.clone(),
            actor_user_id: actor_user_id.to_string(),
            reviewed_head_oid: reviewed_head_oid.to_string(),
            now_unix: unix_now()?,
        })
        .await?)
}

pub(crate) async fn publish_request_checks_change(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    mutation: &RequestChecksMutation,
) {
    if mutation.queued_github_push {
        state.after_commit([AfterCommit::Wake(Wakeup::GitHubPushes)]);
    }
    crate::use_cases::request_auto_merge::after_auto_merges_stopped(
        state,
        mutation.stopped_auto_merge.clone(),
    );
    state
        .after_commit_request_state(incarnation, &mutation.evaluation.request_id)
        .await;
}

#[derive(Clone, Default)]
pub(crate) struct RequestCheckRecoveryCursor {
    after_id: Option<String>,
}

const RECOVERY_BATCH_SIZE: u64 = 8;

impl BackgroundWork {
    pub(crate) fn start_request_check_recovery(&mut self) {
        self.spawn_with_progress(
            BackgroundLoop {
                name: "request check recovery",
                cadence: Cadence::AfterPass {
                    delay: CHECK_RECOVERY_INTERVAL,
                    wakeup: None,
                },
                readiness: Readiness::SchemaRequired,
            },
            RequestCheckRecoveryCursor::default(),
            |state, mut cursor| async move {
                let result = reconcile_request_checks_once(&state, &mut cursor)
                    .await
                    .map(drop);
                (cursor, result)
            },
        );
    }
}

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
                evaluation.asks_github() && evaluation.changes_github_workflows.is_none()
            }) {
                let git = RepositoryGit::load(state, &repo.incarnation()).await?;
                let views = git.views(state).await?;
                let changed =
                    changes_github_workflow_files(state, &repo, &request, evaluation, &views, None)
                        .await?;
                if state
                    .metadata
                    .requests()
                    .record_request_workflow_changes(&repo.incarnation(), &request, changed)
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
