use crate::config::public_app_origin;
pub(crate) mod imports;
pub(crate) mod runs;

use super::responses::{
    ConnectGitHubRepositoryRequest, GitHubAuthorizeRequest, GitHubAuthorizeResponse,
    GitHubConnectionParts, GitHubConnectionResponse, GitHubConnectionTestResponse,
    GitHubSetupRequest, GitHubSetupResponse, GitHubWorkflowNamesResponse,
    GitHubWorkflowRunListResponse, GitHubWorkflowRunsResponse, SetGitHubMainPublicationRequest,
    SetGitHubMainSyncRequest, SetGitHubRequiredChecksRequest,
    SetGitHubReviewBotPullRequestsRequest, SetGitHubReviewBotsRequest,
    SetGitHubReviewRequestCommentRequest, SetGitHubRunImportCountRequest,
    StartGitHubIssueImportRequest, github_checks_response, github_connection_response,
    github_connection_test_response, github_repository_response, github_workflow_run_response,
};
use crate::after_commit::{AfterCommit, Wakeup};
use crate::{
    error::ApiError,
    github::{
        GitHubApp, GitHubRepository,
        setup_tokens::{ConnectGrant, GrantedRepository},
        webhook::{GITHUB_DELIVERY_HEADER, GITHUB_EVENT_HEADER, GITHUB_SIGNATURE_HEADER},
    },
    http::extract::{
        Deferred, RepoPath, ScopeCaller, ScopeUser, UserJson, WithBody, deferred_parts, paginate,
        path,
    },
    http::extract::{find_read_access, require_full_view_member},
    persistence::unix_now,
    repo_events::RepoChangeReason,
    state::AppState,
    use_cases::github::{self},
};
use axum::{
    Json,
    body::{Body, Bytes},
    extract::{Path, Query, State, rejection::PathRejection},
    http::{HeaderMap, StatusCode, request::Parts},
    response::{IntoResponse as _, Response},
};
use futures_util::StreamExt as _;
use scope_domain::{
    github::connection::{
        ConnectGitHubRepository, GitHubConnection, can_publish_main_to_github,
        can_publish_to_github, ensure_can_manage_github_connection,
    },
    github::connection_test::{GitHubInstallationState, require_connected},
    github::issue_import::default_github_issue_import_view,
    github::review_bots::GitHubReviewBotInput,
    github::run_import::GITHUB_RUN_IMPORT_DEFAULT_COUNT,
    repository::{RepositoryIncarnation, access::RepositoryAccessContext, repo_id},
    views::ViewId,
};
use scope_postgres::db::{GitHubWorkflowRunCursor, GitHubWorkflowRunPageQuery};
use scope_product_analytics::{EventSource, ProductEvent};
use serde::Deserialize;

const WORKFLOW_RUN_PAGE_SIZE: usize = 50;

type ConnectionResult = Result<Json<GitHubConnectionResponse>, ApiError>;
type MaintainerJson<T> = WithBody<GitHubMaintainer, Json<T>>;

#[derive(Debug, Deserialize)]
pub(crate) struct GitHubWorkflowRunsQuery {
    pub(crate) workflow: Option<String>,
    pub(crate) after: Option<String>,
}

pub(crate) struct GitHubMaintainer {
    user_id: String,
    source: EventSource,
    context: RepositoryAccessContext,
}

impl GitHubMaintainer {
    fn repo_id(&self) -> &str {
        &self.context.record.id
    }

    async fn connected(&self, state: &AppState) -> Result<GitHubConnection, ApiError> {
        let connection = state
            .metadata
            .repositories()
            .github_connection(self.repo_id())
            .await?;
        Ok(require_connected(connection.as_ref())?.clone())
    }

    async fn changed(
        &self,
        state: &AppState,
        incarnation: &RepositoryIncarnation,
    ) -> ConnectionResult {
        state.after_commit([AfterCommit::request_summary(
            incarnation,
            RepoChangeReason::GitHubConnectionChanged,
        )]);
        connection_response(state, &self.context).await.map(Json)
    }
}

impl Deferred for GitHubMaintainer {
    type Input = (String, String);

    async fn input(parts: &mut Parts, state: &AppState) -> Result<Self::Input, PathRejection> {
        path(parts, state).await
    }

    async fn resolve(
        state: &AppState,
        headers: &HeaderMap,
        (owner, repo): Self::Input,
    ) -> Result<Self, ApiError> {
        let ScopeCaller { user, source } = ScopeCaller::resolve(state, headers, ()).await?;
        let context = maintainer_access(state, &owner, &repo, &user.id).await?;
        Ok(Self {
            user_id: user.id,
            source,
            context,
        })
    }
}

deferred_parts!(GitHubMaintainer);

pub(crate) async fn get_github_connection(
    State(state): State<AppState>,
    maintainer: GitHubMaintainer,
) -> ConnectionResult {
    connection_response(&state, &maintainer.context)
        .await
        .map(Json)
}

pub(crate) async fn start_github_authorization(
    State(state): State<AppState>,
    WithBody(maintainer, Json(input)): MaintainerJson<GitHubAuthorizeRequest>,
) -> Result<Json<GitHubAuthorizeResponse>, ApiError> {
    let record = &maintainer.context.record;
    let target = (record.owner_handle.as_str(), Some(record.name.as_str()));
    authorization(&state, target, &maintainer.user_id, &input)
}

fn authorization(
    state: &AppState,
    (owner, repo): (&str, Option<&str>),
    user_id: &str,
    input: &GitHubAuthorizeRequest,
) -> Result<Json<GitHubAuthorizeResponse>, ApiError> {
    let app = state.github_app()?;
    let setup_state = app
        .setup_tokens()
        .setup_state(owner, repo, user_id, unix_now()?);
    let callback = format!(
        "{}/github/setup",
        callback_origin(state, input.web_origin.as_deref())?
    );
    Ok(Json(GitHubAuthorizeResponse {
        authorize_url: app.authorize_url(&setup_state, &callback),
    }))
}

pub(crate) async fn complete_github_setup(
    State(state): State<AppState>,
    WithBody(ScopeUser(user), Json(input)): UserJson<GitHubSetupRequest>,
) -> Result<Json<GitHubSetupResponse>, ApiError> {
    let app = state.github_app()?;
    let now = unix_now()?;
    let setup_state = app.setup_tokens().open_setup_state(&input.state, now)?;
    if setup_state.user_id != user.id {
        return Err(ApiError::forbidden(
            "Another Scope account started this GitHub setup. Start again.",
        ));
    }
    let context = match &setup_state.repo {
        Some(repo) => Some(maintainer_access(&state, &setup_state.owner, repo, &user.id).await?),
        None => None,
    };
    let user_token = app.exchange_user_code(&input.code).await?;
    let pushable = app.user_pushable_repositories(&user_token).await?;
    let grant = app.setup_tokens().connect_grant(
        &setup_state,
        pushable
            .iter()
            .map(|pushable| GrantedRepository {
                id: pushable.repository.id,
                installation_id: pushable.installation_id,
            })
            .collect(),
        now,
    );
    let repositories = state.metadata.repositories();
    let run_import_count = match &context {
        Some(context) => {
            repositories
                .github_run_import_count(&context.record.id)
                .await?
        }
        None => GITHUB_RUN_IMPORT_DEFAULT_COUNT,
    };
    Ok(Json(GitHubSetupResponse {
        run_import_count,
        owner_handle: setup_state.owner,
        repo_name: context.map(|context| context.record.name),
        repositories: pushable
            .into_iter()
            .map(|pushable| github_repository_response(pushable.repository))
            .collect(),
        install_url: app.install_url(),
        grant,
    }))
}

async fn granted_repository(
    app: &GitHubApp,
    grant: &ConnectGrant,
    github_repository_id: u64,
) -> Result<(u64, GitHubRepository), ApiError> {
    let Some(installation_id) = grant.installation_for(github_repository_id) else {
        return Err(ApiError::forbidden(
            "Your GitHub account cannot push that repository through the Scope GitHub App.",
        ));
    };
    let repository = app
        .installation_repository(installation_id, github_repository_id)
        .await?
        .ok_or_else(|| {
            ApiError::forbidden(
                "The Scope GitHub App cannot reach that repository. Add it to the installation on GitHub, then connect again.",
            )
        })?;
    Ok((installation_id, repository))
}

async fn still_reachable(
    app: &GitHubApp,
    installation_id: u64,
    github_repository_id: u64,
) -> Result<bool, ApiError> {
    let (installation, repository) = tokio::join!(
        app.installation(installation_id),
        app.installation_repository(installation_id, github_repository_id),
    );
    Ok(installation?.state == GitHubInstallationState::Active && repository?.is_some())
}

pub(crate) async fn connect_github_repository(
    State(state): State<AppState>,
    WithBody(m, Json(input)): MaintainerJson<ConnectGitHubRepositoryRequest>,
) -> ConnectionResult {
    let app = state.github_app()?;
    let grant = app
        .setup_tokens()
        .open_connect_grant(&input.grant, unix_now()?)?;
    let granted = grant
        .repo
        .as_deref()
        .map(|repo| repo_id(&grant.owner, repo));
    if grant.user_id != m.user_id || granted.as_deref() != Some(m.repo_id()) {
        return Err(ApiError::forbidden(
            "This GitHub setup was for another repository or account. Start again from repository settings.",
        ));
    }
    let (installation_id, repository) =
        granted_repository(app, &grant, input.github_repository_id).await?;
    let repository_id = repository.id;
    let (_, incarnation) = state
        .metadata
        .repositories()
        .connect_github_repository(
            ConnectGitHubRepository {
                repository_id: m.repo_id().to_string(),
                installation_id,
                github_repository_id: repository_id,
                github_full_name: repository.full_name,
                github_private: repository.private,
                acknowledge_public: input.acknowledge_public,
                sends_nothing: false,
                run_import_count: input.run_import_count,
                user_id: m.user_id.clone(),
                now_unix: unix_now()?,
            },
            async || still_reachable(app, installation_id, repository_id).await,
        )
        .await?;
    state.after_commit([
        AfterCommit::Wake(Wakeup::GitHubPushes),
        AfterCommit::Wake(Wakeup::GitHubRunImports),
        AfterCommit::Analytics(
            ProductEvent::github_repository_connected(&m.user_id, incarnation.incarnation_id())
                .with_source(m.source),
        ),
    ]);
    m.changed(&state, &incarnation).await
}

pub(crate) async fn disconnect_github_repository(
    State(state): State<AppState>,
    m: GitHubMaintainer,
) -> ConnectionResult {
    let incarnation = state
        .metadata
        .repositories()
        .disconnect_github_repository(m.repo_id(), &m.user_id)
        .await?;
    state.after_commit([AfterCommit::Analytics(
        ProductEvent::github_repository_disconnected(&m.user_id, incarnation.incarnation_id())
            .with_source(m.source),
    )]);
    m.changed(&state, &incarnation).await
}

pub(crate) async fn set_github_required_checks(
    State(state): State<AppState>,
    WithBody(m, Json(input)): MaintainerJson<SetGitHubRequiredChecksRequest>,
) -> ConnectionResult {
    let (names, incarnation) = state
        .metadata
        .repositories()
        .set_github_required_checks(m.repo_id(), &m.user_id, input.names)
        .await?;
    state.after_commit([AfterCommit::Analytics(
        ProductEvent::github_required_checks_updated(
            &m.user_id,
            incarnation.incarnation_id(),
            names.len(),
        )
        .with_source(m.source),
    )]);
    m.changed(&state, &incarnation).await
}

pub(crate) async fn set_github_review_bots(
    State(state): State<AppState>,
    WithBody(m, Json(input)): MaintainerJson<SetGitHubReviewBotsRequest>,
) -> ConnectionResult {
    let bots = input
        .bots
        .into_iter()
        .map(|bot| GitHubReviewBotInput {
            login: bot.login,
            required: bot.required,
        })
        .collect();
    let (_, incarnation) = state
        .metadata
        .repositories()
        .set_github_review_bots(m.repo_id(), &m.user_id, bots)
        .await?;
    state.after_commit([AfterCommit::Wake(Wakeup::GitHubReviewImports)]);
    m.changed(&state, &incarnation).await
}

pub(crate) async fn set_github_review_bot_pull_requests(
    State(state): State<AppState>,
    WithBody(m, Json(input)): MaintainerJson<SetGitHubReviewBotPullRequestsRequest>,
) -> ConnectionResult {
    let incarnation = state
        .metadata
        .repositories()
        .set_github_review_bot_pull_requests(m.repo_id(), &m.user_id, input.enabled, unix_now()?)
        .await?;
    state.after_commit([AfterCommit::Wake(Wakeup::GitHubPullRequests)]);
    m.changed(&state, &incarnation).await
}

pub(crate) async fn set_github_review_request_comment(
    State(state): State<AppState>,
    WithBody(m, Json(input)): MaintainerJson<SetGitHubReviewRequestCommentRequest>,
) -> ConnectionResult {
    let incarnation = state
        .metadata
        .repositories()
        .set_github_review_request_comment(m.repo_id(), &m.user_id, &input.comment)
        .await?;
    m.changed(&state, &incarnation).await
}

pub(crate) async fn confirm_public_github_repository(
    State(state): State<AppState>,
    m: GitHubMaintainer,
) -> ConnectionResult {
    let incarnation = state
        .metadata
        .repositories()
        .acknowledge_public_github_repository(m.repo_id(), &m.user_id)
        .await?;
    state.after_commit([AfterCommit::Wake(Wakeup::GitHubPushes)]);
    m.changed(&state, &incarnation).await
}

pub(crate) async fn set_github_run_import_count(
    State(state): State<AppState>,
    WithBody(m, Json(input)): MaintainerJson<SetGitHubRunImportCountRequest>,
) -> ConnectionResult {
    let (_, incarnation) = state
        .metadata
        .repositories()
        .set_github_run_import_count(m.repo_id(), &m.user_id, input.count)
        .await?;
    m.changed(&state, &incarnation).await
}

pub(crate) async fn set_github_main_publication(
    State(state): State<AppState>,
    WithBody(m, Json(input)): MaintainerJson<SetGitHubMainPublicationRequest>,
) -> ConnectionResult {
    let (incarnation, queued) = state
        .metadata
        .repositories()
        .set_github_main_publication(m.repo_id(), &m.user_id, input.enabled, unix_now()?)
        .await?;
    if queued {
        state.after_commit([AfterCommit::Wake(Wakeup::GitHubPushes)]);
    }
    m.changed(&state, &incarnation).await
}

pub(crate) async fn set_github_main_sync(
    State(state): State<AppState>,
    WithBody(m, Json(input)): MaintainerJson<SetGitHubMainSyncRequest>,
) -> ConnectionResult {
    let incarnation = state
        .metadata
        .repositories()
        .set_github_main_sync(m.repo_id(), &m.user_id, input.enabled, unix_now()?)
        .await?;
    if input.enabled {
        state.after_commit([
            AfterCommit::Wake(Wakeup::GitHubMainSyncs),
            AfterCommit::Wake(Wakeup::GitHubPushes),
        ]);
    }
    m.changed(&state, &incarnation).await
}

pub(crate) async fn start_github_run_import(
    State(state): State<AppState>,
    m: GitHubMaintainer,
) -> ConnectionResult {
    state.github_app()?;
    let (_, incarnation) = state
        .metadata
        .repositories()
        .start_github_run_import(m.repo_id(), &m.user_id, unix_now()?)
        .await?;
    state.after_commit([AfterCommit::Wake(Wakeup::GitHubRunImports)]);
    m.changed(&state, &incarnation).await
}

pub(crate) async fn start_github_issue_import(
    State(state): State<AppState>,
    WithBody(m, Json(input)): MaintainerJson<StartGitHubIssueImportRequest>,
) -> ConnectionResult {
    state.github_app()?;
    let view = ViewId::parse(&input.view)?;
    let (_, incarnation) = state
        .metadata
        .repositories()
        .start_github_issue_import(m.repo_id(), &m.user_id, view, unix_now()?)
        .await?;
    state.after_commit([AfterCommit::Wake(Wakeup::GitHubIssueImports)]);
    m.changed(&state, &incarnation).await
}

pub(crate) async fn test_github_connection(
    State(state): State<AppState>,
    maintainer: GitHubMaintainer,
) -> Result<Json<GitHubConnectionTestResponse>, ApiError> {
    let connection = maintainer.connected(&state).await?;
    let results = github::checks::run_github_connection_test(&state, &connection).await?;
    Ok(Json(github_connection_test_response(results)))
}

pub(crate) async fn get_github_checks(
    State(state): State<AppState>,
    maintainer: GitHubMaintainer,
) -> Result<Response, ApiError> {
    let connection = maintainer.connected(&state).await?;
    let (catalog, until_sent) =
        github::checks::read_github_check_catalog(&state, &connection, &maintainer.user_id).await?;
    let answer = Json(github_checks_response(catalog)).into_response();
    Ok(answer.map(|body| {
        Body::from_stream(body.into_data_stream().map(move |chunk| {
            let _held = &until_sent;
            chunk
        }))
    }))
}

pub(crate) async fn run_history_connection(
    state: &AppState,
    user_id: &str,
    owner: &str,
    repo: &str,
) -> Result<Option<GitHubConnection>, ApiError> {
    let context = require_full_view_member(state, user_id, owner, repo).await?;
    Ok(state
        .metadata
        .repositories()
        .github_connection(&context.record.id)
        .await?
        .filter(|_| state.github.is_some()))
}

pub(crate) async fn get_github_workflow_runs(
    State(state): State<AppState>,
    Path((owner, repo)): RepoPath,
    Query(query): Query<GitHubWorkflowRunsQuery>,
    ScopeUser(user): ScopeUser,
) -> Result<Json<GitHubWorkflowRunsResponse>, ApiError> {
    let Some(connection) = run_history_connection(&state, &user.id, &owner, &repo).await? else {
        return Ok(Json(GitHubWorkflowRunsResponse {
            configured: state.github.is_some(),
            github: None,
        }));
    };
    let workflow_name = query.workflow.as_deref().filter(|name| !name.is_empty());
    let after = query
        .after
        .as_deref()
        .map(parse_workflow_run_cursor)
        .transpose()?;
    let runs = state
        .metadata
        .repositories()
        .github_workflow_run_page(GitHubWorkflowRunPageQuery {
            repo_id: &connection.repository_id,
            github_repository_id: connection.github_repository_id,
            workflow_name,
            after,
            limit: (WORKFLOW_RUN_PAGE_SIZE + 1) as u64,
        })
        .await?;
    let (runs, next_cursor) = paginate(runs, WORKFLOW_RUN_PAGE_SIZE, |last| {
        encode_workflow_run_cursor(last.run.listed_at_unix(), last.run.github_run_id)
    });
    Ok(Json(GitHubWorkflowRunsResponse {
        configured: true,
        github: Some(GitHubWorkflowRunListResponse {
            actions_url: format!("https://github.com/{}/actions", connection.github_full_name),
            workflow_runs: runs.into_iter().map(github_workflow_run_response).collect(),
            next_cursor,
        }),
    }))
}

pub(crate) async fn get_github_workflow_names(
    State(state): State<AppState>,
    Path((owner, repo)): RepoPath,
    ScopeUser(user): ScopeUser,
) -> Result<Json<GitHubWorkflowNamesResponse>, ApiError> {
    let context = require_full_view_member(&state, &user.id, &owner, &repo).await?;
    let repositories = state.metadata.repositories();
    let Some(connection) = repositories.github_connection(&context.record.id).await? else {
        return Ok(Json(GitHubWorkflowNamesResponse {
            workflows: Vec::new(),
        }));
    };
    let workflows = repositories
        .github_workflow_names(&context.record.id, connection.github_repository_id)
        .await?;
    Ok(Json(GitHubWorkflowNamesResponse { workflows }))
}

fn encode_workflow_run_cursor(listed_at_unix: u64, github_run_id: u64) -> String {
    format!("{listed_at_unix}.{github_run_id}")
}

fn parse_workflow_run_cursor(value: &str) -> Result<GitHubWorkflowRunCursor, ApiError> {
    value
        .split_once('.')
        .and_then(|(listed_at, run_id)| {
            Some(GitHubWorkflowRunCursor {
                listed_at_unix: listed_at.parse().ok()?,
                github_run_id: run_id.parse().ok()?,
            })
        })
        .ok_or_else(|| ApiError::bad_request("invalid workflow run cursor"))
}

pub(crate) async fn receive_github_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let app = state.github_app()?;
    let signature = headers
        .get(GITHUB_SIGNATURE_HEADER)
        .and_then(|value| value.to_str().ok());
    if !app.webhook_signature_matches(signature, &body) {
        return Err(ApiError::unauthorized("invalid GitHub webhook signature"));
    }
    let event = headers
        .get(GITHUB_EVENT_HEADER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let delivery_id = headers
        .get(GITHUB_DELIVERY_HEADER)
        .and_then(|value| value.to_str().ok())
        .filter(|delivery_id| !delivery_id.is_empty())
        .ok_or_else(|| ApiError::bad_request("missing GitHub delivery id"))?;
    github::webhook_deliveries::accept_github_delivery(
        &state,
        delivery_id,
        event,
        &body,
        unix_now()?,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

fn callback_origin(state: &AppState, web_origin: Option<&str>) -> Result<String, ApiError> {
    let public = || public_app_origin("connect GitHub");
    let Some(web_origin) = web_origin else {
        return public();
    };
    let origin = url::Url::parse(web_origin)
        .ok()
        .filter(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.path() == "/"
                && url.query().is_none()
                && url.fragment().is_none()
                && url.username().is_empty()
                && url.password().is_none()
        })
        .map(|url| url.origin().ascii_serialization());
    let allowed = origin.filter(|origin| {
        public().is_ok_and(|public| &public == origin)
            || state.clerk.token_policy.is_authorized_party(origin)
    });
    allowed.ok_or_else(|| {
        ApiError::bad_request("This page's address is not an allowed Scope web origin.")
    })
}

async fn maintainer_access(
    state: &AppState,
    owner: &str,
    repo: &str,
    user_id: &str,
) -> Result<RepositoryAccessContext, ApiError> {
    let context = find_read_access(state, owner, repo, Some(user_id)).await?;
    ensure_can_manage_github_connection(context.access.clone())?;
    context.ensure_run_reader()?;
    Ok(context)
}

async fn connection_response(
    state: &AppState,
    context: &RepositoryAccessContext,
) -> Result<GitHubConnectionResponse, ApiError> {
    let repositories = state.metadata.repositories();
    let id = &context.record.id;
    let read = repositories.github_connection_read(id).await?;
    let issue_import_default_view = read
        .as_ref()
        .filter(|read| read.connection.is_connected())
        .map(|read| default_github_issue_import_view(&read.connection, &context.views));
    let main_sync = repositories.github_main_sync(id).await?;
    let main_conflict_request = match &main_sync {
        Some(sync) => {
            repositories
                .github_main_conflict_request(id, sync.github_repository_id, None)
                .await?
        }
        None => None,
    };
    let parts = GitHubConnectionParts {
        main_sync,
        main_conflict_request,
        required_checks: repositories.github_required_checks(id).await?,
        review_bots: repositories.github_review_bots(id).await?,
        unlisted_review_bots: repositories.github_unlisted_review_bots(id).await?,
        run_import_count: repositories.github_run_import_count(id).await?,
        run_import: repositories.github_run_import(id).await?,
        issue_import: repositories.github_issue_import(id).await?,
        main_push: repositories.latest_github_main_push(id).await?,
        can_confirm_public: can_publish_to_github(context.access.clone()),
        can_publish_main: can_publish_main_to_github(&context.access, &context.views),
        issue_import_default_view,
        read,
    };
    Ok(github_connection_response(state.github.is_some(), parts))
}
