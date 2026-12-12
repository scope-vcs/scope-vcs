use crate::{
    error::{ApiError, ErrorKind},
    operation_analytics::{ObservedId, ObservedOperation, request_stack_depth},
    state::AppState,
    vcs::request_merge::{MergeAttempts, NativeMergeCommand},
};
use scope_domain::{
    repository::{RepoRecord, access::RepositoryAccess},
    requests::{Request, request_actor_role},
};
use scope_postgres::{db::ExpectedRequestAutoMerge, error::PostgresError};
use scope_product_analytics::{EventSource, ProductEvent, ProductOperation, RequestMergeMode};

mod gate;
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

const AUTHORIZATION_ATTEMPTS: usize = 5;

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
    let mut attempts = MergeAttempts::default();
    let mut authorization = 1;
    loop {
        let checked = authorize_merge(state, command).await?;
        authorized(&checked);
        let record = checked.context.record.clone();
        let failure = match merge_authorized(state, command, checked, &mut attempts).await {
            Err(failure) => failure,
            merged => return merged,
        };
        if !retries_authorization(&failure, authorization, &attempts)
            || !authorization_moved(state, &record).await?
        {
            return Err(failure);
        }
        tracing::debug!(
            authorization,
            "the repository moved after the merge was authorized; authorizing again"
        );
        authorization += 1;
    }
}

async fn authorization_moved(state: &AppState, record: &RepoRecord) -> Result<bool, ApiError> {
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
    attempts: &mut MergeAttempts,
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
    let merged_event_id = crate::persistence::generate_prefixed_id("event_request_merged")
        .map_err(RequestMergeFailure::Other)?;
    let merged = crate::vcs::request_merge::merge_request(
        state,
        &context,
        NativeMergeCommand {
            request: &request,
            actor_user_id: &command.actor_user_id,
            expected_auto_merge: command.expected_auto_merge.clone(),
            merged_event_id,
            analytics_event,
        },
        attempts,
    )
    .await?;
    merged_result(state, command, merged)
        .await
        .map_err(|failure| RequestMergeFailure::Settled(failure.into_api_error()))
}

async fn merged_result(
    state: &AppState,
    command: &MergeRequestCommand,
    request: Request,
) -> Result<MergeRequestResult, RequestMergeFailure> {
    let reader = crate::http::extract::find_read_access(
        state,
        &command.owner,
        &command.repo_name,
        Some(&command.actor_user_id),
    )
    .await?;
    let main_oid = state
        .metadata
        .repositories()
        .repository_main_oid(&reader)
        .await?;
    Ok(MergeRequestResult {
        main_oid,
        access: reader.access.clone(),
        views: reader.views,
        actor_user_id: command.actor_user_id.clone(),
        request,
    })
}

fn retries_authorization(
    failure: &RequestMergeFailure,
    authorization: usize,
    attempts: &MergeAttempts,
) -> bool {
    failure.is_conflict() && authorization < AUTHORIZATION_ATTEMPTS && attempts.remain()
}

pub(crate) enum RequestMergeFailure {
    Other(ApiError),
    MergeConflict(ApiError),
    Settled(ApiError),
}

impl RequestMergeFailure {
    fn is_conflict(&self) -> bool {
        matches!(self, Self::Other(error) if error.kind == ErrorKind::Conflict)
    }

    pub(crate) fn error(&self) -> &ApiError {
        match self {
            Self::Other(error) | Self::MergeConflict(error) | Self::Settled(error) => error,
        }
    }

    fn into_api_error(self) -> ApiError {
        match self {
            Self::Other(error) | Self::MergeConflict(error) | Self::Settled(error) => error,
        }
    }
}

impl From<ApiError> for RequestMergeFailure {
    fn from(error: ApiError) -> Self {
        Self::Other(error)
    }
}

impl From<PostgresError> for RequestMergeFailure {
    fn from(error: PostgresError) -> Self {
        Self::Other(error.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorization_retries_share_the_commit_budget_and_stop_on_settled_failures() {
        let moved = RequestMergeFailure::Other(ApiError::conflict(
            "repository content changed while reading its history; retry",
        ));
        let fresh = MergeAttempts::default();
        assert!(retries_authorization(&moved, 1, &fresh));
        assert!(!retries_authorization(
            &moved,
            AUTHORIZATION_ATTEMPTS,
            &fresh
        ));
        assert!(!retries_authorization(
            &moved,
            1,
            &MergeAttempts::exhausted()
        ));
        for failure in [
            RequestMergeFailure::MergeConflict(ApiError::conflict("request conflicts with main")),
            RequestMergeFailure::Settled(ApiError::conflict("auto-merge stopped")),
            RequestMergeFailure::Other(ApiError::infrastructure_unavailable("store down")),
        ] {
            assert!(!retries_authorization(&failure, 1, &fresh));
        }
    }
}
