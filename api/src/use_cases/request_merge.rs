use crate::{
    error::ApiError,
    git::{import::ReceivePackUpdate, pool_pack::StagedPoolPack, repository_git::RepositoryGit},
    operation_analytics::{ObservedId, ObservedOperation, request_stack_depth},
    state::AppState,
};
use scope_domain::{
    landing_file::RepositoryLandingFileMutation,
    repository::updates::RequestMergeOrigin,
    repository::{RepositoryIncarnation, access::RepositoryAccess},
    requests::{Request, request_actor_role},
};
#[cfg(test)]
use scope_postgres::db::MergeRequestContentCommand;
use scope_postgres::db::{ExpectedRequestAutoMerge, ExpectedRequestMergeEvidence};
use scope_product_analytics::{EventSource, ProductEvent, ProductOperation, RequestMergeMode};

mod committer;
mod failures;
mod gate;
mod prepare;
mod tree;
pub(crate) use committer::MergeCommitter;
use committer::MergeSubmission;
pub(crate) use failures::RequestMergeFailure;
use gate::{CheckedMerge, authorize_merge, ensure_checks_cleared};

#[derive(Clone)]
pub(crate) struct MergeRequestCommand {
    pub(crate) owner: String,
    pub(crate) repo_name: String,
    pub(crate) request_id: String,
    pub(crate) actor_user_id: String,
    pub(crate) expected_head_oid: Option<String>,
    pub(crate) expected_auto_merge: Option<ExpectedRequestAutoMerge>,
    pub(crate) source: EventSource,
}

impl MergeRequestCommand {
    fn merge_mode(&self) -> RequestMergeMode {
        if self.expected_auto_merge.is_some() {
            RequestMergeMode::AutoMerge
        } else {
            RequestMergeMode::Manual
        }
    }
}

pub(crate) struct MergeRequestResult {
    pub(crate) main_oid: Option<String>,
    pub(crate) access: RepositoryAccess,
    pub(crate) views: scope_domain::views::Views,
    pub(crate) actor_user_id: String,
    pub(crate) request: Request,
}

pub(crate) struct PreparedRequestMerge {
    pub(crate) repository_id: String,
    pub(crate) repository_incarnation: RepositoryIncarnation,
    pub(crate) expected_git_frontier: scope_domain::repository::git::GitFrontier,
    pub(crate) expected_repo_change_version: u64,
    pub(crate) prepared_request_head_oid: String,
    pub(crate) expected_merge_evidence: ExpectedRequestMergeEvidence,
    pub(crate) stack_children: Vec<scope_postgres::db::RequestStackChildFacts>,
    pub(crate) origin: RequestMergeOrigin,
    pub(crate) landing_file_mutation: RepositoryLandingFileMutation,
    pub(crate) update: ReceivePackUpdate,
    pub(crate) staged_pack: StagedPoolPack,
}

const MERGE_ATTEMPTS: usize = 5;

#[tracing::instrument(skip_all, name = "use_case.request.merge")]
pub(crate) async fn merge_request(
    state: &AppState,
    command: MergeRequestCommand,
) -> Result<MergeRequestResult, ApiError> {
    let observed = ObservedOperation {
        actor_user_id: &command.actor_user_id,
        operation: ProductOperation::Merge,
        source: command.source,
        repository_id: ObservedId::default(),
        request_id: ObservedId::default(),
    };
    observed
        .run(state, async {
            Box::pin(authorize_and_merge(state, &command, |checked| {
                observed
                    .repository_id
                    .resolve(&checked.context.record.incarnation_id);
                observed.request_id.resolve(&checked.request.id);
            }))
            .await
            .map_err(RequestMergeFailure::into_api_error)
        })
        .await
}

pub(crate) async fn merge_request_inner(
    state: &AppState,
    command: &MergeRequestCommand,
) -> Result<MergeRequestResult, RequestMergeFailure> {
    Box::pin(authorize_and_merge(state, command, |_| ())).await
}

async fn authorize_and_merge(
    state: &AppState,
    command: &MergeRequestCommand,
    authorized: impl Fn(&CheckedMerge),
) -> Result<MergeRequestResult, RequestMergeFailure> {
    let mut attempt = 1;
    loop {
        let checked = authorize_merge(state, command).await?;
        authorized(&checked);
        let record = checked.context.record.clone();
        let failure = match merge_authorized(state, command, checked).await {
            Err(failure) => failure,
            merged => return merged,
        };
        if !retries_preparation(&failure, attempt)
            || !native_authorization_moved(state, &record).await?
        {
            return Err(failure);
        }
        tracing::debug!(
            attempt,
            "the repository moved after the merge was authorized; authorizing again"
        );
        attempt += 1;
    }
}

async fn native_authorization_moved(
    state: &AppState,
    record: &scope_domain::repository::RepoRecord,
) -> Result<bool, ApiError> {
    if record.vcs_backend != scope_domain::repository::VcsBackend::Native {
        return Ok(false);
    }
    let current = state
        .metadata
        .native_vcs()
        .repository_change_version(&record.id)
        .await?;
    Ok(current != Some(record.change_version))
}

async fn merge_authorized(
    state: &AppState,
    command: &MergeRequestCommand,
    checked: CheckedMerge,
) -> Result<MergeRequestResult, RequestMergeFailure> {
    crate::use_cases::github::check_results::confirm_recent_github_checks(state, &checked.request)
        .await?;
    ensure_checks_cleared(state, command, &checked).await?;
    let CheckedMerge {
        context, request, ..
    } = checked;
    let analytics_event = ProductEvent::request_merged(
        &command.actor_user_id,
        &context.record.incarnation_id,
        &request.id,
        request.view.clone(),
        request_actor_role(context.access.clone()),
        command.merge_mode(),
        request_stack_depth(&request),
    )
    .with_source(command.source);
    let merged_event_id = crate::persistence_ids::generate_prefixed_id("event_request_merged")
        .map_err(RequestMergeFailure::Other)?;
    if context.record.vcs_backend == scope_domain::repository::VcsBackend::Native {
        let merged = crate::vcs::request_merge::merge_request(
            state,
            &context,
            crate::vcs::request_merge::NativeMergeCommand {
                request: &request,
                actor_user_id: &command.actor_user_id,
                expected_auto_merge: command.expected_auto_merge.clone(),
                merged_event_id,
                analytics_event,
            },
        )
        .await?;
        return merged_result(state, command, merged, None).await;
    }
    let incarnation = context.incarnation();
    let landed = MergeCommitter::submit(
        state,
        MergeSubmission {
            command: command.clone(),
            request,
            incarnation: incarnation.clone(),
            merged_event_id,
            analytics_event,
        },
    )
    .await?;

    merged_result(
        state,
        command,
        landed.request,
        Some((&incarnation, landed.main_oid)),
    )
    .await
}

async fn merged_result(
    state: &AppState,
    command: &MergeRequestCommand,
    request: Request,
    git_main: Option<(&RepositoryIncarnation, String)>,
) -> Result<MergeRequestResult, RequestMergeFailure> {
    let reader = crate::repo_access::find_read_access(
        state,
        &command.owner,
        &command.repo_name,
        Some(&command.actor_user_id),
    )
    .await?;
    let access = reader.access.clone();
    let main_oid = match git_main {
        Some((_, main_oid)) if access.reads_full_view(&reader.views) => Some(main_oid),
        Some((incarnation, _)) => {
            RepositoryGit::load(state, incarnation)
                .await?
                .view_head(
                    state,
                    access.required_reader_view().map_err(ApiError::from)?,
                )
                .await?
        }
        None => {
            state
                .metadata
                .repositories()
                .repository_main_oid(&reader)
                .await?
        }
    };
    Ok(MergeRequestResult {
        main_oid,
        access,
        views: reader.views,
        actor_user_id: command.actor_user_id.clone(),
        request,
    })
}

fn retries_preparation(failure: &RequestMergeFailure, attempt: usize) -> bool {
    failure.is_conflict() && attempt < MERGE_ATTEMPTS
}

#[cfg(test)]
pub(crate) struct PreparedForTests {
    pub(crate) prepared: PreparedRequestMerge,
    pub(crate) projection_rebuilds: usize,
    pub(crate) anyone_heads:
        std::collections::BTreeMap<scope_domain::views::ViewId, Option<String>>,
}

#[cfg(test)]
pub(crate) async fn prepare_request_merge(
    state: &AppState,
    owner: &str,
    repo_name: &str,
    actor_user_id: &str,
    request: &Request,
) -> Result<PreparedForTests, ApiError> {
    let repo = state
        .metadata
        .repositories()
        .merge_main(owner, repo_name)
        .await?
        .ok_or_else(|| ApiError::not_found("repo not found"))?;
    let mut staging = prepare::MergeStaging::open(state, &repo).await?;
    let prepared = prepare::prepare_merge_on(
        state,
        prepare::MergeAuthor {
            owner,
            repo_name,
            actor_user_id,
        },
        &repo,
        &mut staging,
        request,
    )
    .await;
    let prepared = match prepared {
        Ok((prepared, proposed)) => {
            match prepare::preflight_anyone_views(state, &proposed, &mut staging).await {
                Ok(anyone_heads) => Ok(PreparedForTests {
                    prepared,
                    projection_rebuilds: staging.projection_rebuilds(),
                    anyone_heads,
                }),
                Err(error) => {
                    prepared.staged_pack.discard(state, &repo.record.id).await;
                    Err(error)
                }
            }
        }
        Err(failure) => Err(failure.into_api_error()),
    };
    staging.close()?;
    prepared
}

#[cfg(test)]
pub(crate) async fn persist_prepared_merge_for_tests(
    state: &AppState,
    owner: &str,
    repo_name: &str,
    request_id: &str,
    actor_user_id: &str,
    prepared: PreparedRequestMerge,
) -> Result<Request, ApiError> {
    let repository_id = prepared.repository_id.clone();
    let staged_pack = prepared.staged_pack;
    let turn = state
        .metadata
        .repositories()
        .acquire_merge_turn(&repository_id)
        .await?
        .ok_or_else(|| ApiError::conflict("repository changed while the merge was checked"))?;
    let mutation = state
        .metadata
        .requests()
        .merge_request_content(
            &turn,
            MergeRequestContentCommand {
                owner: owner.to_string(),
                name: repo_name.to_string(),
                request_id: request_id.to_string(),
                actor_user_id: actor_user_id.to_string(),
                expected_auto_merge: None,
                merged_event_id: "event_request_merged_test".to_string(),
                expected_git_frontier: prepared.expected_git_frontier,
                expected_repo_change_version: prepared.expected_repo_change_version,
                expected_request_head_oid: prepared.prepared_request_head_oid,
                expected_merge_evidence: prepared.expected_merge_evidence,
                stack_children: prepared.stack_children,
                update: prepared.update.into_reviewed_update(),
                landing_file_mutation: prepared.landing_file_mutation,
                origin: prepared.origin,
                now_unix: 10,
            },
        )
        .await;
    turn.release().await;
    match mutation {
        Ok(mutation) => {
            crate::use_cases::git_receive::best_effort_sync_cache(
                state,
                owner,
                repo_name,
                actor_user_id,
                &prepared.repository_incarnation,
                &staged_pack,
                &mutation.git_head,
            )
            .await;
            staged_pack.finish(state).await;
            Ok(mutation.request.request)
        }
        Err(error) => {
            staged_pack.discard(state, &repository_id).await;
            Err(error.into())
        }
    }
}

#[cfg(test)]
mod tests;
