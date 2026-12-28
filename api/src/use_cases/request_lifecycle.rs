use crate::after_commit::{AfterCommit, Wakeup};
use crate::{
    error::ApiError,
    operation_analytics::{ObservedId, ObservedOperation, request_stack_depth},
    persistence::{generate_prefixed_id, unix_now},
    repo_events::RepoChangeReason,
    state::AppState,
};
use scope_domain::{
    repository::{RepositoryIncarnation, access::RepositoryAccessContext},
    requests::{
        AttachRequestChangeFacts, AttachRequestChangeInput, CloseRequestInput,
        CloseRequestMutation, EditRequestIdentityInput, Request, RequestAutoMergeStopReason,
        RequestCloseAs, RequestCloseReason, RequestLifecycleMutation, RequestTimelineMutation,
        RequestWorkInput, StartRequestInput, StoppedAutoMergeIntent, SubmitRequestInput,
        attach_request_change, close_request as close, edit_request_identity as edit,
        release_request_work, request_actor_role, request_auto_merge_event_id, start_request_work,
        stop_request_auto_merge, submit_request as submit,
    },
};
use scope_postgres::{
    db::{
        AddRequestInviteeCommand, OpenNativeAskCommand, RemoveRequestInviteeCommand,
        RequestInviteeRead, RequestStore, RequestTransaction,
    },
    error::PostgresError,
};
use scope_product_analytics::{EventSource, ProductEvent, ProductOperation, RequestCloseOutcome};

fn summary_changed(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    request: &Request,
    reason: RepoChangeReason,
) {
    state.after_commit([AfterCommit::request_change(
        incarnation,
        &request.view,
        reason,
    )]);
}

#[tracing::instrument(skip_all, name = "use_case.request.start")]
pub(crate) async fn start_request(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    links: scope_postgres::db::StartRequestLinks,
    input: StartRequestInput,
    source: EventSource,
) -> Result<RequestTimelineMutation, ApiError> {
    let author_user_id = input.author_user_id.clone();
    let view = input.view.clone();
    let author_role = input.author_role;
    let mutation = state
        .metadata
        .requests()
        .start_request_linked(input, links)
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
        AfterCommit::request_change(
            incarnation,
            &mutation.request.view,
            RepoChangeReason::RequestStarted,
        ),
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
    summary_changed(
        state,
        incarnation,
        &mutation.request,
        RepoChangeReason::RequestStarted,
    );
    Ok(mutation)
}

#[tracing::instrument(skip_all, name = "use_case.request.submit")]
pub(crate) async fn submit_request(
    state: &AppState,
    repo: &RepositoryAccessContext,
    request: &Request,
    actor_user_id: &str,
    source: EventSource,
) -> Result<RequestLifecycleMutation, ApiError> {
    let persist = async {
        let input = SubmitRequestInput {
            request_id: request.id.clone(),
            actor_user_id: actor_user_id.to_string(),
            event_id: generate_prefixed_id("event_request_submitted")?,
            now_unix: unix_now()?,
        };
        Ok(persist_submission(&state.metadata.requests(), input).await?)
    };
    let (mutation, stopped_auto_merges) = ObservedOperation {
        actor_user_id,
        operation: ProductOperation::Submit,
        source,
        repository_id: ObservedId::known(repo.incarnation().incarnation_id()),
        request_id: ObservedId::known(&request.id),
    }
    .run(state, persist)
    .await?;
    crate::use_cases::request_auto_merge::after_auto_merges_stopped(state, stopped_auto_merges);
    state.after_commit([
        AfterCommit::Analytics(
            ProductEvent::request_submitted(
                actor_user_id,
                repo.incarnation().incarnation_id(),
                &request.id,
                request.view.clone(),
                request_actor_role(repo.access.clone()),
                request_stack_depth(&mutation.request),
            )
            .with_source(source),
        ),
        AfterCommit::request_change(
            &repo.incarnation(),
            &request.view,
            RepoChangeReason::RequestSubmitted,
        ),
        AfterCommit::Wake(Wakeup::GitHubPullRequests),
    ]);
    Ok(mutation)
}

pub(crate) async fn persist_submission(
    store: &RequestStore,
    input: SubmitRequestInput,
) -> Result<(RequestLifecycleMutation, Vec<StoppedAutoMergeIntent>), PostgresError> {
    let tx = store
        .begin_submission(&input.request_id, &input.actor_user_id)
        .await?;
    let now_unix = input.now_unix;
    let mutation = submit(tx.request(), tx.actor(), input)?;
    let stopped = tx.save_submission(&mutation, now_unix).await?;
    tx.commit().await?;
    Ok((mutation, stopped))
}

#[tracing::instrument(skip_all, name = "use_case.request.close")]
pub(crate) async fn close_request(
    state: &AppState,
    repo: &RepositoryAccessContext,
    request: &Request,
    user_id: &str,
    reason: Option<RequestCloseReason>,
    named_request_id: Option<String>,
    source: EventSource,
) -> Result<CloseRequestMutation, ApiError> {
    let (mutation, stopped_auto_merges) = persist_close(
        &state.metadata.requests(),
        CloseRequestCommand {
            request_id: request.id.clone(),
            actor_user_id: user_id.to_string(),
            reason,
            named_request_id,
            event_id: generate_prefixed_id("event_request_closed_")?,
            now_unix: unix_now()?,
        },
    )
    .await?;
    let (outcome, reason) = match &mutation {
        CloseRequestMutation::DeletedDraft { .. } => (
            RequestCloseOutcome::DraftDeleted,
            RepoChangeReason::RequestDeleted,
        ),
        CloseRequestMutation::Closed { .. } => {
            (RequestCloseOutcome::Closed, RepoChangeReason::RequestClosed)
        }
    };
    state.after_commit([
        AfterCommit::Analytics(
            ProductEvent::request_closed(
                user_id,
                repo.incarnation().incarnation_id(),
                &request.id,
                request.view.clone(),
                request_actor_role(repo.access.clone()),
                outcome,
            )
            .with_source(source),
        ),
        AfterCommit::request_change(&repo.incarnation(), &request.view, reason),
    ]);
    crate::use_cases::request_auto_merge::after_auto_merges_stopped(state, stopped_auto_merges);
    Ok(mutation)
}

#[derive(Clone, Debug)]
pub(crate) struct CloseRequestCommand {
    pub(crate) request_id: String,
    pub(crate) actor_user_id: String,
    pub(crate) reason: Option<RequestCloseReason>,
    pub(crate) named_request_id: Option<String>,
    pub(crate) event_id: String,
    pub(crate) now_unix: u64,
}

pub(crate) async fn persist_close(
    store: &RequestStore,
    command: CloseRequestCommand,
) -> Result<(CloseRequestMutation, Vec<StoppedAutoMergeIntent>), PostgresError> {
    let tx = store
        .begin_request_with_stack(&command.request_id, &command.actor_user_id)
        .await?;
    let named = tx
        .named_requests(command.named_request_id.as_slice())
        .await?
        .pop();
    let reason = RequestCloseAs::new(command.reason, named)?;
    let facts = tx.close_facts().await?;
    let now_unix = command.now_unix;
    let mut mutation = close(
        tx.request().clone(),
        facts.events,
        facts.revisions,
        CloseRequestInput {
            request_id: command.request_id,
            actor_user_id: command.actor_user_id,
            actor_is_maintainer: tx.repository().access.is_maintainer(),
            reason,
            event_id: command.event_id,
            now_unix,
        },
    )?;
    let stopped = match (&mutation, &facts.active_auto_merge) {
        (CloseRequestMutation::Closed { request, .. }, Some(locked)) => {
            Some(stop_request_auto_merge(
                request,
                locked.intent(),
                RequestAutoMergeStopReason::RequestClosed,
                request_auto_merge_event_id("stopped", &locked.intent().id),
                now_unix,
            )?)
        }
        _ => None,
    };
    let stopped_auto_merges = tx
        .save_close(
            &mutation,
            facts.active_auto_merge.zip(stopped.as_ref()),
            now_unix,
        )
        .await?;
    if let (CloseRequestMutation::Closed { request, .. }, Some(stopped)) = (&mut mutation, stopped)
    {
        *request = stopped.request;
    }
    tx.commit().await?;
    Ok((mutation, stopped_auto_merges))
}

pub(crate) async fn start_work(
    state: &AppState,
    repo: &RepositoryAccessContext,
    input: RequestWorkInput,
) -> Result<RequestTimelineMutation, ApiError> {
    let tx = state
        .metadata
        .requests()
        .begin_request(&input.request_id, &input.actor_user_id)
        .await?;
    let event_id_exists = tx.event_id_exists(&input.event_id).await?;
    let mutation = start_request_work(tx.request().clone(), tx.actor(), event_id_exists, input)?;
    saved(state, repo, tx, mutation).await
}

pub(crate) async fn release_work(
    state: &AppState,
    repo: &RepositoryAccessContext,
    input: RequestWorkInput,
) -> Result<RequestTimelineMutation, ApiError> {
    let tx = state
        .metadata
        .requests()
        .begin_request(&input.request_id, &input.actor_user_id)
        .await?;
    let event_id_exists = tx.event_id_exists(&input.event_id).await?;
    let mutation = release_request_work(tx.request().clone(), tx.actor(), event_id_exists, input)?;
    saved(state, repo, tx, mutation).await
}

pub(crate) async fn attach_change(
    state: &AppState,
    repo: &RepositoryAccessContext,
    input: AttachRequestChangeInput,
) -> Result<RequestTimelineMutation, ApiError> {
    let tx = state
        .metadata
        .requests()
        .begin_request_change_attach(&input.request_id, &input.actor_user_id)
        .await?;
    let facts = AttachRequestChangeFacts {
        event_id_exists: tx.event_id_exists(&input.event_id).await?,
        another_request_has_name: tx.another_request_has_name(&input.name).await?,
    };
    let mutation = attach_request_change(tx.request().clone(), tx.actor(), facts, input)?;
    saved(state, repo, tx, mutation).await
}

async fn saved(
    state: &AppState,
    repo: &RepositoryAccessContext,
    tx: RequestTransaction,
    mutation: RequestTimelineMutation,
) -> Result<RequestTimelineMutation, ApiError> {
    tx.save_work_change(&mutation).await?;
    tx.commit().await?;
    summary_changed(
        state,
        &repo.incarnation(),
        &mutation.request,
        RepoChangeReason::RequestWorkChanged,
    );
    Ok(mutation)
}

pub(crate) async fn edit_request_identity(
    state: &AppState,
    repo: &RepositoryAccessContext,
    input: EditRequestIdentityInput,
) -> Result<RequestTimelineMutation, ApiError> {
    let mutation = persist_identity_edit(&state.metadata.requests(), input).await?;
    summary_changed(
        state,
        &repo.incarnation(),
        &mutation.request,
        RepoChangeReason::RequestIdentityEdited,
    );
    Ok(mutation)
}

pub(crate) async fn persist_identity_edit(
    store: &RequestStore,
    input: EditRequestIdentityInput,
) -> Result<RequestTimelineMutation, PostgresError> {
    let tx = store
        .begin_request(&input.request_id, &input.actor_user_id)
        .await?;
    let event_id_exists = tx.event_id_exists(&input.event_id).await?;
    let now_unix = input.now_unix;
    let new_description_markdown = input.description_markdown.clone();
    let mutation = edit(tx.request().clone(), tx.actor(), event_id_exists, input)?;
    tx.save_identity_edit(&mutation, new_description_markdown.as_deref(), now_unix)
        .await?;
    tx.commit().await?;
    Ok(mutation)
}

pub(crate) async fn add_request_invitee(
    state: &AppState,
    repo: &RepositoryAccessContext,
    command: AddRequestInviteeCommand,
) -> Result<RequestInviteeRead, ApiError> {
    let invitee = state
        .metadata
        .requests()
        .add_request_invitee(command)
        .await?;
    state.after_commit([AfterCommit::request_summary(
        &repo.incarnation(),
        RepoChangeReason::RequestInviteeAdded,
    )]);
    Ok(invitee)
}

pub(crate) async fn remove_request_invitee(
    state: &AppState,
    repo: &RepositoryAccessContext,
    command: RemoveRequestInviteeCommand,
) -> Result<RequestInviteeRead, ApiError> {
    let invitee = state
        .metadata
        .requests()
        .remove_request_invitee(command)
        .await?;
    state.after_commit([AfterCommit::request_summary(
        &repo.incarnation(),
        RepoChangeReason::RequestInviteeRemoved,
    )]);
    Ok(invitee)
}
