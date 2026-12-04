use super::{
    GitHubApp,
    client::{rate_limit_retry_at, unavailable},
};
use crate::{error::ApiError, persistence::unix_now};
use reqwest::{Method, StatusCode, header::HeaderMap};
use scope_domain::requests::{
    GitHubPullRequestHead, GitHubPullRequestMerge, GitHubPullRequestsBasedOnBranch,
};
use serde::{Deserialize, de::DeserializeOwned};

const PAGE_SIZE: usize = 100;
const MAX_PAGES: usize = 10;
const PERMISSION_MISSING_MESSAGE: &str = "Resource not accessible by integration";

pub(crate) const PULL_REQUEST_PERMISSION_MESSAGE: &str = "The Scope GitHub App may not open \
    pull requests in this GitHub repository. Accept its request for the Pull requests read and \
    write permission on GitHub; the next push to this request tries again.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GitHubPullRequestRecord {
    pub(crate) number: u64,
    pub(crate) url: String,
    pub(crate) base: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GitHubPullRequestSnapshot {
    pub(crate) url: String,
    pub(crate) base: String,
    pub(crate) head_oid: String,
    pub(crate) open: bool,
    pub(crate) merge: Option<GitHubPullRequestMerge>,
    pub(crate) closed_by: Option<String>,
}

#[derive(Debug)]
pub(crate) enum PullRequestCallError {
    Unreachable,
    PermissionMissing,
    Forbidden,
    RateLimited { retry_at_unix: u64 },
    Rejected(String),
    Failed(ApiError),
}

impl From<ApiError> for PullRequestCallError {
    fn from(error: ApiError) -> Self {
        Self::Failed(error)
    }
}

#[derive(Deserialize)]
struct PullRequestBody {
    number: u64,
    html_url: String,
    base: BranchBody,
}

#[derive(Deserialize)]
struct BranchBody {
    #[serde(rename = "ref")]
    name: String,
}

#[derive(Deserialize)]
struct PullRequestHeadBody {
    head: HeadBranchBody,
}

#[derive(Deserialize)]
struct HeadBranchBody {
    #[serde(rename = "ref")]
    name: String,
    repo: Option<RepositoryIdBody>,
}

#[derive(Deserialize)]
struct RepositoryIdBody {
    id: u64,
}

#[derive(Deserialize)]
struct ErrorBody {
    message: String,
    #[serde(default)]
    errors: Vec<ErrorDetail>,
}

#[derive(Deserialize)]
struct ErrorDetail {
    message: Option<String>,
}

#[derive(Deserialize)]
struct Ignored {}

#[derive(Deserialize)]
struct PullRequestStateBody {
    html_url: String,
    state: String,
    base: BranchBody,
    head: HeadBody,
    #[serde(default)]
    merged: bool,
    merge_commit_sha: Option<String>,
}

#[derive(Deserialize)]
struct HeadBody {
    sha: String,
}

#[derive(Deserialize)]
struct ComparisonBody {
    status: String,
}

#[derive(Deserialize)]
struct IssueBody {
    closed_by: Option<UserBody>,
}

#[derive(Deserialize)]
struct UserBody {
    login: String,
}

#[derive(Deserialize)]
struct CommentBody {
    body: Option<String>,
    user: Option<UserBody>,
}

impl From<PullRequestBody> for GitHubPullRequestRecord {
    fn from(body: PullRequestBody) -> Self {
        Self {
            number: body.number,
            url: body.html_url,
            base: body.base.name,
        }
    }
}

impl GitHubApp {
    pub(crate) fn bot_login(&self) -> String {
        format!("{}[bot]", self.slug)
    }

    pub(crate) async fn open_pull_request_for_head(
        &self,
        installation_id: u64,
        full_name: &str,
        head_branch: &str,
    ) -> Result<Option<GitHubPullRequestRecord>, PullRequestCallError> {
        let owner = full_name
            .split_once('/')
            .map_or(full_name, |(owner, _)| owner);
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("state", "open")
            .append_pair("head", &format!("{owner}:{head_branch}"))
            .finish();
        let open: Vec<PullRequestBody> = self
            .pull_request_call(
                installation_id,
                Method::GET,
                &format!("/repos/{full_name}/pulls?{query}"),
                "/repos/{owner}/{repo}/pulls",
                None,
            )
            .await?;
        Ok(open.into_iter().next().map(Into::into))
    }

    pub(crate) async fn open_pull_requests_based_on(
        &self,
        installation_id: u64,
        full_name: &str,
        base_branch: &str,
    ) -> Result<GitHubPullRequestsBasedOnBranch, PullRequestCallError> {
        let mut heads = Vec::new();
        for page in 1..=MAX_PAGES {
            let query = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("state", "open")
                .append_pair("base", base_branch)
                .append_pair("per_page", &PAGE_SIZE.to_string())
                .append_pair("page", &page.to_string())
                .finish();
            let open: Vec<PullRequestHeadBody> = self
                .pull_request_call(
                    installation_id,
                    Method::GET,
                    &format!("/repos/{full_name}/pulls?{query}"),
                    "/repos/{owner}/{repo}/pulls",
                    None,
                )
                .await?;
            let last_page = open.len() < PAGE_SIZE;
            heads.extend(open.into_iter().map(|pull_request| GitHubPullRequestHead {
                github_repository_id: pull_request.head.repo.map(|repository| repository.id),
                branch: pull_request.head.name,
            }));
            if last_page {
                return Ok(GitHubPullRequestsBasedOnBranch::Open(heads));
            }
        }
        Ok(GitHubPullRequestsBasedOnBranch::OpenBeyondListed(heads))
    }

    pub(crate) async fn create_pull_request(
        &self,
        installation_id: u64,
        full_name: &str,
        head_branch: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<GitHubPullRequestRecord, PullRequestCallError> {
        self.pull_request_call::<PullRequestBody>(
            installation_id,
            Method::POST,
            &format!("/repos/{full_name}/pulls"),
            "/repos/{owner}/{repo}/pulls",
            Some(serde_json::json!({
                "title": title,
                "head": head_branch,
                "base": base,
                "body": body,
                "draft": false,
            })),
        )
        .await
        .map(Into::into)
    }

    pub(crate) async fn update_pull_request(
        &self,
        installation_id: u64,
        full_name: &str,
        number: u64,
        change: serde_json::Value,
    ) -> Result<GitHubPullRequestRecord, PullRequestCallError> {
        self.pull_request_call::<PullRequestBody>(
            installation_id,
            Method::PATCH,
            &format!("/repos/{full_name}/pulls/{number}"),
            "/repos/{owner}/{repo}/pulls/{pull_number}",
            Some(change),
        )
        .await
        .map(Into::into)
    }

    pub(crate) async fn comment_on_pull_request(
        &self,
        installation_id: u64,
        full_name: &str,
        number: u64,
        body: &str,
    ) -> Result<(), PullRequestCallError> {
        self.pull_request_call::<Ignored>(
            installation_id,
            Method::POST,
            &format!("/repos/{full_name}/issues/{number}/comments"),
            "/repos/{owner}/{repo}/issues/{issue_number}/comments",
            Some(serde_json::json!({ "body": body })),
        )
        .await
        .map(drop)
    }

    pub(crate) async fn branch_contains(
        &self,
        installation_id: u64,
        full_name: &str,
        branch: &str,
        commit_oid: &str,
    ) -> Result<bool, PullRequestCallError> {
        let comparison: ComparisonBody = self
            .pull_request_call(
                installation_id,
                Method::GET,
                &format!("/repos/{full_name}/compare/{branch}...{commit_oid}"),
                "/repos/{owner}/{repo}/compare/{basehead}",
                None,
            )
            .await?;
        match comparison.status.as_str() {
            "behind" | "identical" => Ok(true),
            "ahead" | "diverged" => Ok(false),
            status => Err(unavailable(format!(
                "GitHub compared {commit_oid} with {branch} as {status}"
            ))
            .into()),
        }
    }

    pub(crate) async fn pull_request_snapshot(
        &self,
        installation_id: u64,
        full_name: &str,
        number: u64,
    ) -> Result<GitHubPullRequestSnapshot, PullRequestCallError> {
        let pull_request: PullRequestStateBody = self
            .pull_request_call(
                installation_id,
                Method::GET,
                &format!("/repos/{full_name}/pulls/{number}"),
                "/repos/{owner}/{repo}/pulls/{pull_number}",
                None,
            )
            .await?;
        let open = pull_request.state == "open";
        let merge = match (pull_request.merged, pull_request.merge_commit_sha) {
            (false, _) => None,
            (true, Some(merge_commit_oid)) => Some(GitHubPullRequestMerge {
                merge_commit_oid,
                head_oid: pull_request.head.sha.clone(),
            }),
            (true, None) => {
                return Err(unavailable(format!(
                    "GitHub reported pull request {number} merged without a merge commit"
                ))
                .into());
            }
        };
        let closed_by = if open || merge.is_some() {
            None
        } else {
            self.pull_request_call::<IssueBody>(
                installation_id,
                Method::GET,
                &format!("/repos/{full_name}/issues/{number}"),
                "/repos/{owner}/{repo}/issues/{issue_number}",
                None,
            )
            .await?
            .closed_by
            .map(|user| user.login)
        };
        Ok(GitHubPullRequestSnapshot {
            url: pull_request.html_url,
            base: pull_request.base.name,
            head_oid: pull_request.head.sha,
            open,
            merge,
            closed_by,
        })
    }

    pub(crate) async fn app_commented_with(
        &self,
        installation_id: u64,
        full_name: &str,
        number: u64,
        marker: &str,
    ) -> Result<bool, PullRequestCallError> {
        let bot_login = self.bot_login();
        for page in 1..=MAX_PAGES {
            let comments: Vec<CommentBody> = self
                .pull_request_call(
                    installation_id,
                    Method::GET,
                    &format!(
                        "/repos/{full_name}/issues/{number}/comments?per_page={PAGE_SIZE}&page={page}"
                    ),
                    "/repos/{owner}/{repo}/issues/{issue_number}/comments",
                    None,
                )
                .await?;
            if comments.iter().any(|comment| {
                comment
                    .user
                    .as_ref()
                    .is_some_and(|user| user.login == bot_login)
                    && comment
                        .body
                        .as_deref()
                        .is_some_and(|body| body.contains(marker))
            }) {
                return Ok(true);
            }
            if comments.len() < PAGE_SIZE {
                break;
            }
        }
        Ok(false)
    }

    pub(super) async fn pull_request_call<T: DeserializeOwned>(
        &self,
        installation_id: u64,
        method: Method,
        path: &str,
        route: &'static str,
        body: Option<serde_json::Value>,
    ) -> Result<T, PullRequestCallError> {
        self.pull_request_response(installation_id, method, path, route, body)
            .await
            .map(|(value, _)| value)
    }

    pub(super) async fn pull_request_response<T: DeserializeOwned>(
        &self,
        installation_id: u64,
        method: Method,
        path: &str,
        route: &'static str,
        body: Option<serde_json::Value>,
    ) -> Result<(T, HeaderMap), PullRequestCallError> {
        let Some(token) = self.installation_token(installation_id).await? else {
            return Err(PullRequestCallError::Unreachable);
        };
        let mut request = self.request(method, path).bearer_auth(token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = scope_service_runtime::outbound_http::send_traced(request, route)
            .await
            .map_err(|error| {
                unavailable(format!("GitHub was unreachable: {}", error.without_url()))
            })?;
        let status = response.status();
        let headers = response.headers().clone();
        if status.is_success() {
            return response
                .json()
                .await
                .map(|value| (value, headers))
                .map_err(|error| {
                    unavailable(format!("GitHub answered unreadably: {error}")).into()
                });
        }
        let detail = response
            .text()
            .await
            .ok()
            .and_then(|body| serde_json::from_str::<ErrorBody>(&body).ok());
        Err(refusal(status, &headers, detail, route, unix_now()?))
    }
}

fn refusal(
    status: StatusCode,
    headers: &HeaderMap,
    detail: Option<ErrorBody>,
    route: &str,
    now_unix: u64,
) -> PullRequestCallError {
    let message = detail.as_ref().map(|detail| detail.message.as_str());
    if let Some(retry_at_unix) = rate_limit_retry_at(status, headers, message, now_unix) {
        return PullRequestCallError::RateLimited { retry_at_unix };
    }
    match status {
        StatusCode::NOT_FOUND => PullRequestCallError::Unreachable,
        StatusCode::FORBIDDEN => {
            let permission_missing = detail
                .as_ref()
                .is_some_and(|detail| detail.message == PERMISSION_MISSING_MESSAGE);
            if permission_missing {
                PullRequestCallError::PermissionMissing
            } else {
                PullRequestCallError::Forbidden
            }
        }
        StatusCode::UNPROCESSABLE_ENTITY => {
            PullRequestCallError::Rejected(rejection_message(detail))
        }
        _ => PullRequestCallError::Failed(unavailable(format!(
            "GitHub answered {status} for {route}: {}",
            detail.map(|detail| detail.message).unwrap_or_default()
        ))),
    }
}

fn rejection_message(detail: Option<ErrorBody>) -> String {
    let Some(detail) = detail else {
        return "GitHub refused the pull request.".to_string();
    };
    let reasons = detail
        .errors
        .into_iter()
        .filter_map(|error| error.message)
        .collect::<Vec<_>>();
    let message = if reasons.is_empty() {
        detail.message
    } else {
        format!("{}: {}", detail.message, reasons.join("; "))
    };
    format!(
        "GitHub refused the pull request: {}",
        message.chars().take(300).collect::<String>()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000;

    fn classify(status: u16, headers: &[(&str, &str)], message: &str) -> PullRequestCallError {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            map.insert(
                reqwest::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                value.parse().unwrap(),
            );
        }
        let detail = ErrorBody {
            message: message.to_string(),
            errors: Vec::new(),
        };
        refusal(
            StatusCode::from_u16(status).unwrap(),
            &map,
            Some(detail),
            "/repos/{owner}/{repo}/pulls",
            NOW,
        )
    }

    fn retry_at(error: PullRequestCallError) -> Option<u64> {
        match error {
            PullRequestCallError::RateLimited { retry_at_unix } => Some(retry_at_unix),
            PullRequestCallError::Unreachable
            | PullRequestCallError::PermissionMissing
            | PullRequestCallError::Forbidden
            | PullRequestCallError::Rejected(_)
            | PullRequestCallError::Failed(_) => None,
        }
    }

    #[test]
    fn rate_limits_wait_for_githubs_time_and_only_its_own_message_confirms_a_missing_permission() {
        let primary = classify(
            403,
            &[
                ("x-ratelimit-remaining", "0"),
                ("x-ratelimit-reset", "1300"),
            ],
            "API rate limit exceeded for installation ID 7.",
        );
        assert_eq!(retry_at(primary), Some(1_300));
        let told = classify(429, &[("retry-after", "30")], "Too many requests");
        assert_eq!(retry_at(told), Some(1_030));
        let secondary = classify(
            403,
            &[("x-ratelimit-remaining", "4000")],
            "You have exceeded a secondary rate limit. Please wait a few minutes.",
        );
        assert_eq!(
            retry_at(secondary),
            Some(NOW + crate::github::client::SECONDARY_RATE_LIMIT_WAIT_SECS)
        );
        let stale_reset = classify(
            403,
            &[("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", "900")],
            "API rate limit exceeded",
        );
        assert_eq!(retry_at(stale_reset), Some(NOW + 1));

        assert!(matches!(
            classify(
                403,
                &[("x-ratelimit-remaining", "4000")],
                "Resource not accessible by integration"
            ),
            PullRequestCallError::PermissionMissing
        ));
        assert!(matches!(
            classify(
                403,
                &[("x-ratelimit-remaining", "4000")],
                "Repository access blocked"
            ),
            PullRequestCallError::Forbidden
        ));
        assert!(matches!(
            classify(404, &[], "Not Found"),
            PullRequestCallError::Unreachable
        ));
    }
}
