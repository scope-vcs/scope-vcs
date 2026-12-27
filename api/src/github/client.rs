use super::GitHubApp;
use super::webhook::is_commit_oid;
use crate::{error::ApiError, persistence::unix_now};
use jsonwebtoken::{Algorithm, Header};
use reqwest::{Method, RequestBuilder, StatusCode, header::HeaderMap};
use scope_domain::{
    github::connection_test::{
        GitHubInstallationFacts, GitHubInstallationState, GitHubPermissionLevel,
    },
    github::workflow_runs::GitHubWorkflowRun,
    requests::{GitHubCheckConclusion, GitHubCheckRun, GitHubCheckStatus},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

const GITHUB_API_VERSION: &str = "2022-11-28";
pub(super) const PAGE_SIZE: usize = 100;
pub(super) const MAX_LIST_PAGES: usize = 10;
const APP_JWT_BACKDATE_SECS: u64 = 60;
const APP_JWT_LIFETIME_SECS: u64 = 9 * 60;
const INSTALLATION_TOKEN_MARGIN_SECS: u64 = 5 * 60;
pub(super) const SECONDARY_RATE_LIMIT_WAIT_SECS: u64 = 60;

pub(crate) const RATE_LIMIT_MESSAGE: &str = "GitHub's rate limit for the Scope GitHub App was \
    reached; Scope tries again when it resets.";

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub(crate) struct GitHubRepository {
    pub(crate) id: u64,
    pub(crate) full_name: String,
    pub(crate) private: bool,
    pub(crate) default_branch: Option<String>,
    #[serde(default)]
    permissions: Option<RepositoryPermissions>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
struct RepositoryPermissions {
    #[serde(default)]
    admin: bool,
    #[serde(default)]
    maintain: bool,
    #[serde(default)]
    push: bool,
}

impl GitHubRepository {
    fn user_can_push(&self) -> bool {
        self.permissions.is_some_and(|permissions| {
            permissions.push || permissions.maintain || permissions.admin
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PushableRepository {
    pub(crate) installation_id: u64,
    pub(crate) repository: GitHubRepository,
}

pub(super) struct InstallationToken {
    token: String,
    replace_after_unix: u64,
}

#[derive(Serialize)]
struct AppClaims {
    iat: u64,
    exp: u64,
    iss: String,
}

#[derive(Deserialize)]
struct AccessToken {
    token: String,
    expires_at: String,
}

#[derive(Deserialize)]
struct OAuthToken {
    access_token: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Id {
    pub(super) id: u64,
}

#[derive(Deserialize)]
pub(super) struct Login {
    pub(super) login: String,
}

#[derive(Deserialize)]
pub(super) struct HeadBranch {
    #[serde(rename = "ref")]
    pub(super) name: String,
    pub(super) repo: Option<Id>,
}

#[derive(Deserialize)]
pub(super) struct Sha {
    pub(super) sha: String,
}

#[derive(Deserialize)]
struct InstallationsPage {
    installations: Vec<Id>,
}

#[derive(Deserialize)]
struct InstallationDetail {
    suspended_at: Option<String>,
    #[serde(default)]
    permissions: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct RepositoriesPage {
    repositories: Vec<GitHubRepository>,
}

#[derive(Deserialize)]
struct CheckRunsPage {
    check_runs: Vec<CheckRun>,
}

#[derive(Deserialize)]
struct CheckRun {
    id: u64,
    name: String,
    status: String,
    conclusion: Option<String>,
    details_url: Option<String>,
    html_url: Option<String>,
    check_suite: Option<Id>,
}

#[derive(Deserialize)]
struct WorkflowRunsPage {
    workflow_runs: Vec<WorkflowRun>,
}

#[derive(Deserialize)]
struct WorkflowRun {
    id: u64,
    name: Option<String>,
    head_branch: Option<String>,
    head_sha: String,
    event: String,
    status: Option<String>,
    conclusion: Option<String>,
    html_url: String,
    check_suite_id: Option<u64>,
    run_started_at: Option<String>,
    #[serde(default = "first_attempt")]
    run_attempt: u32,
    updated_at: String,
}

pub(crate) struct WorkflowRunListPage {
    pub(crate) runs: Vec<GitHubWorkflowRun>,
    pub(crate) more: bool,
}

#[derive(Deserialize)]
struct ErrorBody {
    message: String,
}

pub(super) fn first_attempt() -> u32 {
    1
}

pub(super) fn outcome(
    status: Option<&str>,
    conclusion: Option<&str>,
) -> Option<(GitHubCheckStatus, Option<GitHubCheckConclusion>)> {
    let status: GitHubCheckStatus = parse_enum(status?)?;
    let conclusion = match conclusion {
        Some(conclusion) => Some(parse_enum(conclusion)?),
        None => None,
    };
    ((status == GitHubCheckStatus::Completed) == conclusion.is_some())
        .then_some((status, conclusion))
}

pub(super) fn unreadable<T>(
    kind: &str,
    id: u64,
    status: Option<&str>,
    conclusion: Option<&str>,
) -> Option<T> {
    tracing::warn!(
        id,
        status,
        conclusion,
        "skipping a GitHub {kind} Scope cannot read"
    );
    None
}

impl WorkflowRun {
    fn into_domain(self) -> Option<GitHubWorkflowRun> {
        let (Some((status, conclusion)), Some(updated_at_unix), true) = (
            outcome(self.status.as_deref(), self.conclusion.as_deref()),
            parse_time(&self.updated_at),
            is_commit_oid(&self.head_sha),
        ) else {
            return unreadable(
                "workflow run",
                self.id,
                self.status.as_deref(),
                self.conclusion.as_deref(),
            );
        };
        Some(GitHubWorkflowRun {
            github_run_id: self.id,
            workflow_name: self
                .name
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| "Workflow".to_string()),
            head_branch: self.head_branch,
            head_oid: self.head_sha,
            event: self.event,
            status,
            conclusion,
            html_url: self.html_url,
            check_suite_id: self.check_suite_id,
            run_started_at_unix: self.run_started_at.as_deref().and_then(parse_time),
            run_attempt: self.run_attempt.max(1),
            updated_at_unix,
        })
    }
}

pub(super) fn parse_time(value: &str) -> Option<u64> {
    OffsetDateTime::parse(value, &Rfc3339)
        .ok()
        .and_then(|time| u64::try_from(time.unix_timestamp()).ok())
}

impl CheckRun {
    fn into_domain(self, commit_oid: &str) -> Option<GitHubCheckRun> {
        let Some((status, conclusion)) = outcome(Some(&self.status), self.conclusion.as_deref())
        else {
            return unreadable(
                "check run",
                self.id,
                Some(&self.status),
                self.conclusion.as_deref(),
            );
        };
        Some(GitHubCheckRun {
            commit_oid: commit_oid.to_string(),
            name: self.name,
            github_check_run_id: self.id,
            status,
            conclusion,
            details_url: self.details_url.or(self.html_url),
            check_suite_id: self.check_suite.map(|suite| suite.id),
        })
    }
}

pub(super) fn parse_enum<T: DeserializeOwned>(value: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(value.to_string())).ok()
}

impl GitHubApp {
    pub(crate) async fn exchange_user_code(&self, code: &str) -> Result<String, ApiError> {
        let response = scope_service_runtime::outbound_http::send_traced(
            self.http
                .post(format!("{}/login/oauth/access_token", self.web_url))
                .header(reqwest::header::ACCEPT, "application/json")
                .json(&serde_json::json!({
                "client_id": self.client_id,
                "client_secret": self.client_secret,
                "code": code,
                })),
            "/login/oauth/access_token",
        )
        .await
        .map_err(|error| unavailable(format!("GitHub OAuth was unreachable: {error}")))?;
        if !response.status().is_success() {
            return Err(unavailable(format!(
                "GitHub OAuth answered {}",
                response.status()
            )));
        }
        let token: OAuthToken = response
            .json()
            .await
            .map_err(|error| unavailable(format!("GitHub OAuth answered unreadably: {error}")))?;
        match (token.access_token, token.error) {
            (Some(token), None) => Ok(token),
            (_, error) => {
                tracing::info!(error = ?error, "GitHub refused a setup authorization code");
                Err(ApiError::forbidden(
                    "GitHub did not confirm your account. Start again from repository settings.",
                ))
            }
        }
    }

    pub(crate) async fn user_pushable_repositories(
        &self,
        user_token: &str,
    ) -> Result<Vec<PushableRepository>, ApiError> {
        let installations = self
            .pages::<InstallationsPage, _>(
                user_token,
                "/user/installations",
                "/user/installations",
                |page| page.installations,
            )
            .await?
            .unwrap_or_default();
        let mut pushable = Vec::new();
        for installation in installations {
            let repositories = self
                .pages::<RepositoriesPage, _>(
                    user_token,
                    &format!("/user/installations/{}/repositories", installation.id),
                    "/user/installations/{installation_id}/repositories",
                    |page| page.repositories,
                )
                .await?
                .unwrap_or_default();
            pushable.extend(
                repositories
                    .into_iter()
                    .filter(GitHubRepository::user_can_push)
                    .map(|repository| PushableRepository {
                        installation_id: installation.id,
                        repository,
                    }),
            );
        }
        Ok(pushable)
    }

    pub(crate) async fn installation_repository(
        &self,
        installation_id: u64,
        repository_id: u64,
    ) -> Result<Option<GitHubRepository>, ApiError> {
        Ok(self
            .installation_repositories(installation_id)
            .await?
            .into_iter()
            .find(|repository| repository.id == repository_id))
    }

    pub(crate) async fn installation_repositories(
        &self,
        installation_id: u64,
    ) -> Result<Vec<GitHubRepository>, ApiError> {
        Ok(self
            .installation_pages::<RepositoriesPage, _>(
                installation_id,
                "/installation/repositories",
                "/installation/repositories",
                |page| page.repositories,
            )
            .await?
            .unwrap_or_default())
    }

    pub(crate) async fn installation(
        &self,
        installation_id: u64,
    ) -> Result<GitHubInstallationFacts, ApiError> {
        let request = self
            .request(
                Method::GET,
                &format!("/app/installations/{installation_id}"),
            )
            .bearer_auth(self.app_jwt(unix_now()?)?);
        let installation =
            match send::<InstallationDetail>(request, "/app/installations/{installation_id}")
                .await?
            {
                None => GitHubInstallationFacts {
                    state: GitHubInstallationState::Uninstalled,
                    permissions: Vec::new(),
                },
                Some(detail) => GitHubInstallationFacts {
                    state: if detail.suspended_at.is_some() {
                        GitHubInstallationState::Suspended
                    } else {
                        GitHubInstallationState::Active
                    },
                    permissions: detail
                        .permissions
                        .into_iter()
                        .filter_map(|(name, level)| {
                            GitHubPermissionLevel::parse(&level).map(|level| (name, level))
                        })
                        .collect(),
                },
            };
        if installation.state != GitHubInstallationState::Active {
            self.installation_tokens().remove(&installation_id);
        }
        Ok(installation)
    }

    pub(crate) async fn commit_check_runs(
        &self,
        installation_id: u64,
        full_name: &str,
        commit_oid: &str,
    ) -> Result<Option<Vec<GitHubCheckRun>>, ApiError> {
        Ok(self
            .installation_pages::<CheckRunsPage, _>(
                installation_id,
                &format!("/repos/{full_name}/commits/{commit_oid}/check-runs?filter=all"),
                "/repos/{owner}/{repo}/commits/{commit_oid}/check-runs",
                |page| page.check_runs,
            )
            .await?
            .map(|runs| {
                runs.into_iter()
                    .filter_map(|run| run.into_domain(commit_oid))
                    .collect()
            }))
    }

    pub(crate) async fn workflow_run(
        &self,
        installation_id: u64,
        full_name: &str,
        run_id: u64,
    ) -> Result<Option<GitHubWorkflowRun>, ApiError> {
        Ok(self
            .installation_get::<WorkflowRun>(
                installation_id,
                &format!("/repos/{full_name}/actions/runs/{run_id}"),
                "/repos/{owner}/{repo}/actions/runs/{run_id}",
            )
            .await?
            .and_then(WorkflowRun::into_domain))
    }

    pub(crate) async fn recent_workflow_runs(
        &self,
        installation_id: u64,
        full_name: &str,
        page: usize,
    ) -> Result<Option<WorkflowRunListPage>, ApiError> {
        Ok(self
            .installation_get::<WorkflowRunsPage>(
                installation_id,
                &format!("/repos/{full_name}/actions/runs?per_page={PAGE_SIZE}&page={page}"),
                "/repos/{owner}/{repo}/actions/runs",
            )
            .await?
            .map(|page| WorkflowRunListPage {
                more: page.workflow_runs.len() == PAGE_SIZE,
                runs: page
                    .workflow_runs
                    .into_iter()
                    .filter_map(WorkflowRun::into_domain)
                    .collect(),
            }))
    }

    pub(crate) async fn installation_token(
        &self,
        installation_id: u64,
    ) -> Result<Option<String>, ApiError> {
        let now = unix_now()?;
        if let Some(cached) = self
            .installation_tokens()
            .get(&installation_id)
            .filter(|cached| now < cached.replace_after_unix)
        {
            return Ok(Some(cached.token.clone()));
        }
        let request = self
            .request(
                Method::POST,
                &format!("/app/installations/{installation_id}/access_tokens"),
            )
            .bearer_auth(self.app_jwt(now)?);
        let Some(minted) = send::<AccessToken>(
            request,
            "/app/installations/{installation_id}/access_tokens",
        )
        .await?
        else {
            return Ok(None);
        };
        let expires_at_unix = parse_time(&minted.expires_at).ok_or_else(|| {
            unavailable(format!(
                "GitHub sent an unreadable token expiry {}",
                minted.expires_at
            ))
        })?;
        self.installation_tokens().insert(
            installation_id,
            InstallationToken {
                token: minted.token.clone(),
                replace_after_unix: expires_at_unix.saturating_sub(INSTALLATION_TOKEN_MARGIN_SECS),
            },
        );
        Ok(Some(minted.token))
    }

    #[expect(clippy::expect_used)]
    fn installation_tokens(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::HashMap<u64, InstallationToken>> {
        self.installation_tokens
            .lock()
            .expect("installation token cache holders do not panic, so the lock is never poisoned")
    }

    fn app_jwt(&self, now: u64) -> Result<String, ApiError> {
        jsonwebtoken::encode(
            &Header::new(Algorithm::RS256),
            &AppClaims {
                iat: now.saturating_sub(APP_JWT_BACKDATE_SECS),
                exp: now.saturating_add(APP_JWT_LIFETIME_SECS),
                iss: self.app_id.to_string(),
            },
            &self.private_key,
        )
        .map_err(ApiError::internal)
    }

    async fn paused_token(&self, installation_id: u64) -> Result<Option<String>, ApiError> {
        self.rate_limit_pauses.check(installation_id)?;
        let minted = self.installation_token(installation_id).await;
        self.rate_limit_pauses.note(installation_id, minted)
    }

    pub(super) async fn installation_get<T: DeserializeOwned>(
        &self,
        installation_id: u64,
        path: &str,
        route: &'static str,
    ) -> Result<Option<T>, ApiError> {
        let Some(token) = self.paused_token(installation_id).await? else {
            return Ok(None);
        };
        let answer = send(self.request(Method::GET, path).bearer_auth(token), route).await;
        self.rate_limit_pauses.note(installation_id, answer)
    }

    pub(super) async fn installation_raw(
        &self,
        installation_id: u64,
        (method, path, route): (Method, &str, &'static str),
        build: impl FnOnce(RequestBuilder) -> RequestBuilder,
    ) -> Result<Option<reqwest::Response>, ApiError> {
        let Some(token) = self.installation_token(installation_id).await? else {
            return Ok(None);
        };
        let request = build(self.request(method, path).bearer_auth(token));
        send_raw(request, route).await.map(Some)
    }

    pub(super) async fn installation_pages<P: DeserializeOwned, T>(
        &self,
        installation_id: u64,
        path: &str,
        route: &'static str,
        items: impl Fn(P) -> Vec<T>,
    ) -> Result<Option<Vec<T>>, ApiError> {
        let Some(token) = self.paused_token(installation_id).await? else {
            return Ok(None);
        };
        let listed = self.pages(&token, path, route, items).await;
        self.rate_limit_pauses.note(installation_id, listed)
    }

    async fn pages<P: DeserializeOwned, T>(
        &self,
        token: &str,
        path: &str,
        route: &'static str,
        items: impl Fn(P) -> Vec<T>,
    ) -> Result<Option<Vec<T>>, ApiError> {
        let separator = if path.contains('?') { '&' } else { '?' };
        let items = &items;
        let listed = numbered_pages(|page| async move {
            let path = format!("{path}{separator}per_page={PAGE_SIZE}&page={page}");
            let request = self.request(Method::GET, &path).bearer_auth(token);
            Ok::<_, ApiError>(send::<P>(request, route).await?.map(items))
        })
        .await?;
        Ok(listed.map(|(all, _)| all))
    }

    pub(super) fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.api_url))
            .header(reqwest::header::ACCEPT, "application/vnd.github+json")
            .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
    }
}

pub(super) async fn numbered_pages<T, E, F: Future<Output = Result<Option<Vec<T>>, E>>>(
    mut page: impl FnMut(usize) -> F,
) -> Result<Option<(Vec<T>, bool)>, E> {
    let mut all = Vec::new();
    for number in 1..=MAX_LIST_PAGES {
        let Some(batch) = page(number).await? else {
            return Ok(None);
        };
        let last = batch.len() < PAGE_SIZE;
        all.extend(batch);
        if last {
            return Ok(Some((all, true)));
        }
    }
    Ok(Some((all, false)))
}

pub(super) async fn send_raw(
    request: RequestBuilder,
    route: &'static str,
) -> Result<reqwest::Response, ApiError> {
    scope_service_runtime::outbound_http::send_traced(request, route)
        .await
        .map_err(|error| unavailable(format!("GitHub was unreachable: {}", error.without_url())))
}

pub(super) async fn send<T: DeserializeOwned>(
    request: RequestBuilder,
    route: &'static str,
) -> Result<Option<T>, ApiError> {
    let response = send_raw(request, route).await?;
    let status = response.status();
    if status == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !status.is_success() {
        let url = response.url().path().to_string();
        let headers = response.headers().clone();
        let body = response.text().await.unwrap_or_default();
        let detail = serde_json::from_str::<ErrorBody>(&body)
            .map(|body| body.message)
            .unwrap_or(body);
        if let Some(retry_at_unix) =
            rate_limit_retry_at(status, &headers, Some(&detail), unix_now()?)
        {
            tracing::warn!(route, retry_at_unix, "GitHub's rate limit was reached");
            return Err(ApiError::upstream_rate_limited(
                RATE_LIMIT_MESSAGE,
                retry_at_unix,
            ));
        }
        return Err(unavailable(format!(
            "GitHub answered {status} for {url}: {}",
            detail.chars().take(500).collect::<String>()
        )));
    }
    response
        .json()
        .await
        .map(Some)
        .map_err(|error| unavailable(format!("GitHub answered unreadably: {error}")))
}

pub(super) fn rate_limit_retry_at(
    status: StatusCode,
    headers: &HeaderMap,
    message: Option<&str>,
    now_unix: u64,
) -> Option<u64> {
    let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let seconds = |name: &str| header(name).and_then(|value| value.trim().parse::<u64>().ok());
    let exhausted = header("x-ratelimit-remaining") == Some("0");
    let limit_message =
        message.is_some_and(|message| message.to_ascii_lowercase().contains("rate limit"));
    let rate_limited = matches!(
        status,
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
    ) && (exhausted || header("retry-after").is_some() || limit_message);
    rate_limited.then(|| {
        seconds("retry-after")
            .map(|wait| now_unix.saturating_add(wait))
            .or_else(|| seconds("x-ratelimit-reset").filter(|_| exhausted))
            .unwrap_or_else(|| now_unix.saturating_add(SECONDARY_RATE_LIMIT_WAIT_SECS))
            .max(now_unix.saturating_add(1))
    })
}

pub(super) fn unavailable(diagnostic: String) -> ApiError {
    ApiError::upstream_unavailable(
        "GitHub could not complete the request. Try again.",
        diagnostic,
    )
}
