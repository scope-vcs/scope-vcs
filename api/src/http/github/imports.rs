use super::{authorization, granted_repository, still_reachable};
use crate::{
    after_commit::{AfterCommit, Wakeup},
    error::ApiError,
    http::{
        extract::{ScopeCaller, ScopeUser, UserJson, WithBody},
        responses::{
            GitHubAuthorizeRequest, GitHubAuthorizeResponse, ImportGitHubRepositoryRequest,
            repo_summary_for_access,
        },
    },
    persistence::unix_now,
    state::AppState,
};
use axum::{Json, extract::State};
use scope_api_contract::RepoSummaryResponse;
use scope_domain::views::Views;
use scope_postgres::db::ImportGitHubRepositoryCommand;
use scope_product_analytics::ProductEvent;

pub(crate) async fn start_github_import_authorization(
    State(state): State<AppState>,
    WithBody(ScopeUser(user), Json(input)): UserJson<GitHubAuthorizeRequest>,
) -> Result<Json<GitHubAuthorizeResponse>, ApiError> {
    authorization(&state, (&user.handle, None), &user.id, &input)
}

pub(crate) async fn import_github_repository(
    State(state): State<AppState>,
    WithBody(ScopeCaller { user, source }, Json(input)): WithBody<
        ScopeCaller,
        Json<ImportGitHubRepositoryRequest>,
    >,
) -> Result<Json<RepoSummaryResponse>, ApiError> {
    let app = state.github_app()?;
    let grant = app
        .setup_tokens()
        .open_connect_grant(&input.grant, unix_now()?)?;
    if grant.user_id != user.id || grant.repo.is_some() {
        return Err(ApiError::forbidden(
            "This GitHub setup was for another repository or account. Start again.",
        ));
    }
    let (installation_id, github) =
        granted_repository(app, &grant, input.github_repository_id).await?;
    let github_repository_id = github.id;
    let default_zone = input
        .file_default_zone
        .map(Into::into)
        .unwrap_or_else(|| Views::builtin().full_only_zone().clone());
    if input.preserve_agent_tools
        && (input.keep_in_sync || default_zone != *Views::builtin().full_only_zone())
    {
        return Err(ApiError::bad_request(
            "Agent tools require a one-time private import.",
        ));
    }
    let repo = state
        .metadata
        .repositories()
        .import_github_repository(
            ImportGitHubRepositoryCommand {
                owner_user_id: user.id.clone(),
                name: input.name,
                default_zone,
                team_view: input.team_view,
                preserve_agent_tools: input.preserve_agent_tools,
                installation_id,
                github_repository_id,
                github_full_name: github.full_name,
                github_private: github.private,
                acknowledge_public: input.acknowledge_public,
                keep_in_sync: input.keep_in_sync,
                now_unix: unix_now()?,
            },
            async || still_reachable(app, installation_id, github_repository_id).await,
        )
        .await?;
    state.after_commit([
        AfterCommit::Wake(Wakeup::GitHubMainSyncs),
        AfterCommit::Wake(Wakeup::GitHubRunImports),
        AfterCommit::Analytics(
            ProductEvent::github_repository_connected(
                &user.id,
                repo.incarnation().incarnation_id(),
            )
            .with_source(source),
        ),
    ]);
    repo_summary_for_access(
        &repo.record,
        repo.access_for_user_id(&user.id),
        repo.repo_config.views(),
        0,
        &state.git_public_url,
    )
    .map(Json)
    .ok_or_else(|| ApiError::internal_message("imported repository is missing owner role"))
}

pub(super) async fn preview_paths(
    state: &AppState,
    context: &super::RepositoryAccessContext,
    viewer: Option<&str>,
    parts: &super::GitHubConnectionParts,
) -> Option<Vec<String>> {
    let owner = context.record.owner_user_id.as_str();
    match (&parts.read, &parts.main_sync, &state.github) {
        (Some(read), Some(sync), Some(app))
            if viewer == Some(owner)
                && context.record.lifecycle_state
                    == scope_domain::repository::RepoLifecycleState::AwaitingFirstPush
                && read.connection.connected_by.as_deref() == Some(owner)
                && read.connection.is_connected_to(sync.github_repository_id)
                && sync.enabled_by == owner
                && sync.state.is_working(sync.last_error.as_deref()) =>
        {
            app.import_paths(read.connection.installation_id, sync.github_repository_id)
                .await
        }
        _ => None,
    }
}

pub(crate) async fn set_github_main_sync(
    State(state): State<AppState>,
    WithBody(m, Json(input)): super::MaintainerJson<super::SetGitHubMainSyncRequest>,
) -> super::ConnectionResult {
    let incarnation = state
        .metadata
        .repositories()
        .set_github_main_sync(
            m.repo_id(),
            &m.user_id,
            (input.enabled, input.preserve_agent_tools),
            unix_now()?,
        )
        .await?;
    if input.enabled {
        state.after_commit([
            AfterCommit::Wake(Wakeup::GitHubMainSyncs),
            AfterCommit::Wake(Wakeup::GitHubPushes),
        ]);
    }
    m.changed(&state, &incarnation).await
}
