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
    let repo = state
        .metadata
        .repositories()
        .import_github_repository(
            ImportGitHubRepositoryCommand {
                owner_user_id: user.id.clone(),
                name: input.name,
                default_zone,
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
