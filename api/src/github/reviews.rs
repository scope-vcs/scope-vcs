use super::GitHubApp;
use super::client::{
    Id, RATE_LIMIT_MESSAGE, parse_enum, parse_time, rate_limit_retry_at, read_answer, send_raw,
    unavailable,
};
use crate::{error::ApiError, persistence::unix_now};
use reqwest::{Method, StatusCode};
use scope_domain::{
    github::account::{GitHubAccount, GitHubAccountType},
    github::review_bots::{GitHubPermissionGrant, GitHubRepositoryPermission},
    requests::{
        GitHubCommentPosition, GitHubCommentSubject, GitHubReviewThreadState, RequestDiffSide,
    },
};
use serde::Deserialize;
use serde::de::DeserializeOwned;

const GHOST_ACCOUNT_ID: u64 = 10137;
const GHOST_LOGIN: &str = "ghost";
const GRAPHQL_ROUTE: &str = "/graphql";

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub(crate) struct GitHubUser {
    pub(super) id: u64,
    pub(super) login: String,
    #[serde(rename = "type")]
    pub(super) account_type: String,
    pub(super) avatar_url: Option<String>,
}

impl GitHubUser {
    fn into_account(self) -> Option<GitHubAccount> {
        let account_type =
            parse_enum::<GitHubAccountType>(&self.account_type).unwrap_or(GitHubAccountType::User);
        GitHubAccount::new(self.id, self.login, account_type, self.avatar_url).ok()
    }
}

#[expect(clippy::expect_used)]
pub(crate) fn github_account(user: Option<GitHubUser>) -> GitHubAccount {
    user.and_then(GitHubUser::into_account).unwrap_or_else(|| {
        GitHubAccount::new(GHOST_ACCOUNT_ID, GHOST_LOGIN, GitHubAccountType::User, None)
            .expect("the GitHub ghost account is a valid account")
    })
}

#[derive(Deserialize)]
struct Review {
    id: u64,
    user: Option<GitHubUser>,
    body: Option<String>,
    html_url: String,
    commit_id: Option<String>,
    submitted_at: Option<String>,
}

#[derive(Deserialize)]
struct ReviewComment {
    id: u64,
    in_reply_to_id: Option<u64>,
    user: Option<GitHubUser>,
    body: String,
    html_url: String,
    path: String,
    subject_type: Option<String>,
    side: Option<String>,
    line: Option<u32>,
    start_line: Option<u32>,
    original_line: Option<u32>,
    original_start_line: Option<u32>,
    commit_id: String,
    original_commit_id: String,
    created_at: String,
}

const REVIEW_THREAD_QUERY: &str = "query($id: ID!) { node(id: $id) { \
    ... on PullRequestReviewThread { isResolved \
    resolvedBy { login databaseId avatarUrl } \
    comments(first: 1) { nodes { fullDatabaseId } } } } }";

const PULL_REQUEST_THREADS_QUERY: &str = "query($owner: String!, $name: String!, \
    $number: Int!, $after: String) { repository(owner: $owner, name: $name) { \
    databaseId pullRequest(number: $number) { state headRefOid reviewThreads(first: 100, after: $after) { \
    pageInfo { hasNextPage endCursor } \
    nodes { id isResolved viewerCanResolve resolvedBy { databaseId } \
    comments(first: 1) { nodes { fullDatabaseId } } } } } } }";

#[derive(Deserialize)]
struct GraphQlAnswer<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<GraphQlError>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullRequestThreadsData {
    repository: Option<ThreadsRepository>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadsRepository {
    database_id: u64,
    pull_request: Option<ThreadsPullRequest>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadsPullRequest {
    state: String,
    head_ref_oid: String,
    review_threads: ThreadsPage,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadsPage {
    page_info: PageInfo,
    nodes: Vec<ListedThread>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedThread {
    #[serde(default)]
    viewer_can_resolve: bool,
    id: String,
    is_resolved: bool,
    resolved_by: Option<ListedResolver>,
    comments: Option<ThreadComments>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedResolver {
    database_id: Option<u64>,
}

#[derive(Deserialize)]
struct GraphQlError {
    message: String,
}

#[derive(Deserialize)]
struct ThreadData {
    node: Option<ThreadNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadNode {
    is_resolved: Option<bool>,
    resolved_by: Option<GraphQlUser>,
    comments: Option<ThreadComments>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphQlUser {
    login: String,
    database_id: Option<u64>,
    avatar_url: Option<String>,
}

impl ThreadComments {
    fn root_comment_id(self) -> Option<u64> {
        self.nodes
            .into_iter()
            .next()?
            .full_database_id?
            .parse()
            .ok()
    }
}

#[derive(Deserialize)]
struct ThreadComments {
    nodes: Vec<ThreadComment>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadComment {
    full_database_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GitHubReviewThread {
    pub(crate) resolved: bool,
    pub(crate) resolver: Option<GitHubAccount>,
    pub(crate) root_comment_id: Option<u64>,
}

#[derive(Deserialize)]
struct RepositoryPermission {
    permission: String,
    user: Option<Id>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GitHubPermissionAnswer {
    Known(GitHubPermissionGrant),
    Refused(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GitHubPullReview {
    pub(crate) id: u64,
    pub(crate) author: GitHubAccount,
    pub(crate) body: String,
    pub(crate) source_url: String,
    pub(crate) commit_oid: Option<String>,
    pub(crate) submitted_at_unix: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GitHubPullReviewComment {
    pub(crate) id: u64,
    pub(crate) in_reply_to_id: Option<u64>,
    pub(crate) author: GitHubAccount,
    pub(crate) body: String,
    pub(crate) source_url: String,
    pub(crate) position: GitHubCommentPosition,
    pub(crate) created_at_unix: Option<u64>,
}

impl From<Review> for GitHubPullReview {
    fn from(review: Review) -> Self {
        Self {
            id: review.id,
            author: github_account(review.user),
            body: review.body.unwrap_or_default(),
            source_url: review.html_url,
            commit_oid: review.commit_id,
            submitted_at_unix: review.submitted_at.as_deref().and_then(parse_time),
        }
    }
}

impl From<ReviewComment> for GitHubPullReviewComment {
    fn from(comment: ReviewComment) -> Self {
        let subject = match comment.subject_type.as_deref() {
            Some("file") => GitHubCommentSubject::File,
            _ => GitHubCommentSubject::Line {
                side: match comment.side.as_deref() {
                    Some("LEFT") => RequestDiffSide::Old,
                    _ => RequestDiffSide::New,
                },
                start_line: comment.start_line,
                line: comment.line,
                original_start_line: comment.original_start_line,
                original_line: comment.original_line,
            },
        };
        Self {
            id: comment.id,
            in_reply_to_id: comment.in_reply_to_id,
            author: github_account(comment.user),
            body: comment.body,
            source_url: comment.html_url,
            position: GitHubCommentPosition {
                path: comment.path,
                subject,
                commit_oid: comment.commit_id,
                original_commit_oid: comment.original_commit_id,
            },
            created_at_unix: parse_time(&comment.created_at),
        }
    }
}

impl GitHubApp {
    pub(crate) async fn pull_request_review(
        &self,
        installation_id: u64,
        full_name: &str,
        pull_number: u64,
        review_id: u64,
    ) -> Result<Option<GitHubPullReview>, ApiError> {
        Ok(self
            .installation_get::<Review>(
                installation_id,
                &format!("/repos/{full_name}/pulls/{pull_number}/reviews/{review_id}"),
                "/repos/{owner}/{repo}/pulls/{pull_number}/reviews/{review_id}",
            )
            .await?
            .map(GitHubPullReview::from))
    }

    pub(crate) async fn pull_request_review_comments(
        &self,
        installation_id: u64,
        full_name: &str,
        pull_number: u64,
        review_id: u64,
    ) -> Result<Option<Vec<GitHubPullReviewComment>>, ApiError> {
        let Some(listed) = self
            .installation_pages::<Vec<Id>, _>(
                installation_id,
                &format!("/repos/{full_name}/pulls/{pull_number}/reviews/{review_id}/comments"),
                "/repos/{owner}/{repo}/pulls/{pull_number}/reviews/{review_id}/comments",
                |page| page,
            )
            .await?
        else {
            return Ok(None);
        };
        let mut comments = Vec::with_capacity(listed.len());
        for Id { id } in listed {
            comments.extend(
                self.pull_request_review_comment(installation_id, full_name, id)
                    .await?,
            );
        }
        Ok(Some(comments))
    }

    pub(crate) async fn pull_request_review_comment(
        &self,
        installation_id: u64,
        full_name: &str,
        comment_id: u64,
    ) -> Result<Option<GitHubPullReviewComment>, ApiError> {
        Ok(self
            .installation_get::<ReviewComment>(
                installation_id,
                &format!("/repos/{full_name}/pulls/comments/{comment_id}"),
                "/repos/{owner}/{repo}/pulls/comments/{comment_id}",
            )
            .await?
            .map(GitHubPullReviewComment::from))
    }
}

impl GitHubApp {
    pub(crate) async fn review_thread(
        &self,
        installation_id: u64,
        node_id: &str,
    ) -> Result<Option<GitHubReviewThread>, ApiError> {
        let Some(token) = self.installation_token(installation_id).await? else {
            return Ok(None);
        };
        let variables = serde_json::json!({ "id": node_id });
        let reading = || format!("read review thread {node_id}");
        let data = self.graphql::<ThreadData>(&token, REVIEW_THREAD_QUERY, variables, reading);
        let Some(node) = data.await?.and_then(|data| data.node) else {
            return Ok(None);
        };
        let Some(resolved) = node.is_resolved else {
            return Ok(None);
        };
        Ok(Some(GitHubReviewThread {
            resolved,
            resolver: node.resolved_by.and_then(|user| {
                GitHubAccount::new(
                    user.database_id?,
                    user.login,
                    GitHubAccountType::User,
                    user.avatar_url,
                )
                .ok()
            }),
            root_comment_id: node.comments.and_then(ThreadComments::root_comment_id),
        }))
    }

    async fn graphql_token(&self, installation_id: u64) -> Result<Option<String>, ApiError> {
        self.graphql_pauses.check(installation_id)?;
        let token = self.installation_token(installation_id).await;
        self.graphql_pauses.note(installation_id, token)
    }

    pub(crate) async fn pull_request_review_threads(
        &self,
        installation_id: u64,
        full_name: &str,
        repository_id: u64,
        number: u64,
    ) -> Result<(Option<String>, Vec<GitHubReviewThreadState>), ApiError> {
        let Some((owner, name)) = full_name.split_once('/') else {
            return Ok((None, Vec::new()));
        };
        let Some(token) = self.graphql_token(installation_id).await? else {
            return Ok((None, Vec::new()));
        };
        let mut threads = Vec::new();
        let mut open_head = None;
        let mut after = None::<String>;
        loop {
            let variables = serde_json::json!({ "owner": owner, "name": name, "number": number, "after": after });
            let reading = || format!("list the review threads of {full_name}#{number}");
            let query = PULL_REQUEST_THREADS_QUERY;
            let data = self.graphql::<PullRequestThreadsData>(&token, query, variables, reading);
            let Some(pull) = self
                .graphql_pauses
                .note(installation_id, data.await)?
                .and_then(|data| data.repository)
                .filter(|repository| repository.database_id == repository_id)
                .and_then(|repository| repository.pull_request)
            else {
                return Ok((None, threads));
            };
            let head = (pull.state == "OPEN").then_some(pull.head_ref_oid);
            if after.is_some() && head != open_head {
                return Ok((None, threads));
            }
            open_head = head;
            let page = pull.review_threads;
            threads.extend(
                page.nodes
                    .into_iter()
                    .map(|thread| GitHubReviewThreadState {
                        node_id: thread.id,
                        viewer_can_resolve: thread.viewer_can_resolve,
                        root_comment_id: thread.comments.and_then(ThreadComments::root_comment_id),
                        resolver_github_account_id: thread
                            .resolved_by
                            .and_then(|user| user.database_id),
                        resolved: thread.is_resolved,
                    }),
            );
            match page.page_info.end_cursor {
                Some(cursor) if page.page_info.has_next_page => after = Some(cursor),
                _ => return Ok((open_head, threads)),
            }
        }
    }

    pub(crate) async fn resolve_review_thread(
        &self,
        installation_id: u64,
        node_id: &str,
    ) -> Result<(), ApiError> {
        const MUTATION: &str = "mutation($id: ID!) { resolveReviewThread(input: {threadId: $id}) { thread { id isResolved } } }";
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Resolution {
            resolve_review_thread: Option<Payload>,
        }
        #[derive(Deserialize)]
        struct Payload {
            thread: Option<ListedThread>,
        }
        let failed = || unavailable(format!("GitHub did not confirm resolution of {node_id}"));
        let token = self
            .graphql_token(installation_id)
            .await?
            .ok_or_else(failed)?;
        let result = self
            .graphql::<Resolution>(
                &token,
                MUTATION,
                serde_json::json!({ "id": node_id }),
                || format!("resolve review thread {node_id}"),
            )
            .await;
        self.graphql_pauses
            .note(installation_id, result)?
            .and_then(|data| data.resolve_review_thread?.thread)
            .filter(|thread| thread.id == node_id && thread.is_resolved)
            .map(drop)
            .ok_or_else(failed)
    }

    pub(crate) async fn repository_permission(
        &self,
        installation_id: u64,
        full_name: &str,
        login: &str,
    ) -> Result<GitHubPermissionAnswer, ApiError> {
        const ROUTE: &str = "/repos/{owner}/{repo}/collaborators/{username}/permission";
        let refused = |answer: String| {
            GitHubPermissionAnswer::Refused(format!(
                "GitHub {answer} when Scope asked whether {login} can write to {full_name}."
            ))
        };
        let username = url::form_urlencoded::byte_serialize(login.as_bytes()).collect::<String>();
        let path = format!("/repos/{full_name}/collaborators/{username}/permission");
        let call = (Method::GET, path.as_str(), ROUTE);
        let Some(response) = self.installation_raw(installation_id, call, |r| r).await? else {
            return Ok(refused("refused an installation token".to_string()));
        };
        let status = response.status();
        if matches!(status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND) {
            return Ok(refused(format!("answered {status}")));
        }
        if !status.is_success() {
            return Err(unavailable(format!(
                "GitHub answered {status} for the permission of {login} on {full_name}"
            )));
        }
        let answer = response
            .json::<RepositoryPermission>()
            .await
            .map_err(|error| unavailable(format!("GitHub answered unreadably: {error}")))?;
        let Some(user) = answer.user else {
            return Ok(refused("named no account".to_string()));
        };
        Ok(
            match parse_enum::<GitHubRepositoryPermission>(&answer.permission) {
                Some(permission) => GitHubPermissionAnswer::Known(GitHubPermissionGrant {
                    account_id: user.id,
                    permission,
                }),
                None => refused(format!(
                    "answered the unknown permission {}",
                    answer.permission
                )),
            },
        )
    }

    pub(super) async fn installation_graphql<T: DeserializeOwned>(
        &self,
        installation_id: u64,
        query: &str,
        variables: serde_json::Value,
        reading: impl FnOnce() -> String,
    ) -> Result<Option<T>, ApiError> {
        let Some(token) = self.graphql_token(installation_id).await? else {
            return Ok(None);
        };
        let answer = self.graphql(&token, query, variables, reading).await;
        self.graphql_pauses.note(installation_id, answer)
    }

    async fn graphql<T: DeserializeOwned>(
        &self,
        token: &str,
        query: &str,
        variables: serde_json::Value,
        reading: impl FnOnce() -> String,
    ) -> Result<Option<T>, ApiError> {
        let request = self
            .request(Method::POST, "/graphql")
            .bearer_auth(token)
            .json(&serde_json::json!({ "query": query, "variables": variables }));
        let response = send_raw(request, GRAPHQL_ROUTE).await?;
        let headers = response.headers().clone();
        let Some(answer) = read_answer::<GraphQlAnswer<T>>(response, GRAPHQL_ROUTE).await? else {
            return Ok(None);
        };
        if let Some(error) = answer.errors.first() {
            let message = &error.message;
            let limited = StatusCode::TOO_MANY_REQUESTS;
            if let Some(retry_at_unix) =
                rate_limit_retry_at(limited, &headers, Some(message), unix_now()?)
            {
                return Err(ApiError::upstream_rate_limited(
                    RATE_LIMIT_MESSAGE,
                    retry_at_unix,
                ));
            }
            return Err(unavailable(format!(
                "GitHub could not {}: {message}",
                reading()
            )));
        }
        Ok(answer.data)
    }
}
