use crate::after_commit::AfterCommit;
use crate::{
    error::ApiError, operation_analytics::request_stack_depth, repo_events::RepoChangeReason,
    state::AppState,
};
use scope_domain::{
    repository::RepositoryIncarnation,
    requests::{RequestTimelineMutation, StartRequestInput},
};
use scope_postgres::db::OpenNativeAskCommand;
use scope_product_analytics::{EventSource, ProductEvent};

#[tracing::instrument(skip_all, name = "use_case.request.start")]
pub(crate) async fn start_request(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    resolves: &[String],
    input: StartRequestInput,
    source: EventSource,
) -> Result<RequestTimelineMutation, ApiError> {
    let author_user_id = input.author_user_id.clone();
    let view = input.view.clone();
    let author_role = input.author_role;
    let mutation = state
        .metadata
        .requests()
        .start_request_resolving(input, resolves)
        .await?;
    state.after_commit([
        AfterCommit::Analytics(
            ProductEvent::request_started(
                &author_user_id,
                incarnation.incarnation_id(),
                &mutation.request.id,
                view,
                author_role,
                request_stack_depth(&mutation.request),
            )
            .with_source(source),
        ),
        AfterCommit::request_summary(incarnation, RepoChangeReason::RequestStarted),
    ]);
    Ok(mutation)
}

#[tracing::instrument(skip_all, name = "use_case.request.open_native_ask")]
pub(crate) async fn open_native_ask(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    command: OpenNativeAskCommand,
) -> Result<RequestTimelineMutation, ApiError> {
    let mutation = state
        .metadata
        .requests()
        .open_native_ask_request(command)
        .await?;
    state.after_commit([AfterCommit::request_summary(
        incarnation,
        RepoChangeReason::RequestStarted,
    )]);
    Ok(mutation)
}
