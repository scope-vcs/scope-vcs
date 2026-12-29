use super::GitHubApp;
use super::client::{PAGE_SIZE, parse_time};
use super::reviews::{GitHubUser, github_account};
use crate::error::ApiError;
use scope_domain::requests::{GitHubIssue, GitHubIssueComment};
use serde::{Deserialize, de::IgnoredAny};
use std::collections::BTreeMap;

const LONGEST_COMMENT_LIST: u64 = 100;
const COPILOT_LOGIN_PREFIX: &str = "copilot";
const COMMENTS_FRAGMENT: &str = "fragment Comments on Issue { comments(first: 100) { nodes { \
    fullDatabaseId body url createdAt author { __typename login avatarUrl \
    ... on User { databaseId } ... on Bot { databaseId } ... on Organization { databaseId } } } } }";

#[derive(Deserialize)]
struct Issue {
    number: u64,
    title: String,
    body: Option<String>,
    user: Option<GitHubUser>,
    html_url: String,
    created_at: String,
    comments: u64,
    pull_request: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct IssueComment {
    id: u64,
    user: Option<GitHubUser>,
    body: Option<String>,
    html_url: String,
    created_at: String,
}

#[derive(Deserialize)]
struct IssuesData {
    repository: Option<BTreeMap<String, Option<IssueWithComments>>>,
}

#[derive(Deserialize)]
struct IssueWithComments {
    comments: CommentList,
}

#[derive(Deserialize)]
struct CommentList {
    nodes: Vec<ListedComment>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedComment {
    full_database_id: Option<String>,
    author: Option<ListedAuthor>,
    body: String,
    url: String,
    created_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedAuthor {
    #[serde(rename = "__typename")]
    account_type: String,
    login: String,
    avatar_url: String,
    database_id: Option<u64>,
}

impl ListedAuthor {
    fn into_rest_user(self) -> Option<GitHubUser> {
        let login = match self.account_type.as_str() {
            "User" | "Organization" => self.login,
            "Bot" if !self.login.starts_with(COPILOT_LOGIN_PREFIX) => {
                format!("{}[bot]", self.login)
            }
            _ => return None,
        };
        Some(GitHubUser {
            id: self.database_id?,
            login,
            account_type: self.account_type,
            avatar_url: Some(rest_avatar_url(&self.avatar_url)),
        })
    }
}

impl ListedComment {
    fn into_rest_comment(self) -> Option<GitHubIssueComment> {
        Some(GitHubIssueComment {
            id: self.full_database_id?.parse().ok()?,
            author: github_account(Some(self.author?.into_rest_user()?)),
            body: self.body,
            source_url: self.url,
            created_at_unix: parse_time(&self.created_at),
        })
    }
}

fn rest_avatar_url(url: &str) -> String {
    let Some((address, query)) = url.split_once('?') else {
        return url.to_string();
    };
    let kept = query
        .split('&')
        .filter(|parameter| !parameter.starts_with("u="))
        .collect::<Vec<_>>();
    format!("{address}?{}", kept.join("&"))
}

pub(crate) struct GitHubIssuePage {
    pub(crate) issues: Vec<ListedIssue>,
    pub(crate) more: bool,
}

pub(crate) struct ListedIssue {
    pub(crate) issue: GitHubIssue,
    pub(crate) comment_count: u64,
}

impl GitHubApp {
    pub(crate) async fn open_issues(
        &self,
        installation_id: u64,
        full_name: &str,
        page: usize,
    ) -> Result<Option<GitHubIssuePage>, ApiError> {
        Ok(self
            .installation_get::<Vec<Issue>>(
                installation_id,
                &format!(
                    "/repos/{full_name}/issues?state=open&sort=created&direction=asc\
                     &per_page={PAGE_SIZE}&page={page}"
                ),
                "/repos/{owner}/{repo}/issues",
            )
            .await?
            .map(|listed| GitHubIssuePage {
                more: listed.len() == PAGE_SIZE,
                issues: listed
                    .into_iter()
                    .filter(|issue| issue.pull_request.is_none())
                    .map(|issue| ListedIssue {
                        comment_count: issue.comments,
                        issue: GitHubIssue {
                            number: issue.number,
                            title: issue.title,
                            body: issue.body.unwrap_or_default(),
                            author: github_account(issue.user),
                            source_url: issue.html_url,
                            created_at_unix: parse_time(&issue.created_at),
                        },
                    })
                    .collect(),
            }))
    }

    pub(crate) async fn comments_of_issues(
        &self,
        installation_id: u64,
        full_name: &str,
        comment_counts: &BTreeMap<u64, u64>,
    ) -> Result<BTreeMap<u64, Vec<GitHubIssueComment>>, ApiError> {
        let Some((owner, name)) = full_name.split_once('/') else {
            return Ok(BTreeMap::new());
        };
        let issues = comment_counts
            .iter()
            .filter(|(_, count)| **count <= LONGEST_COMMENT_LIST)
            .map(|(number, _)| format!(" i{number}: issue(number: {number}) {{ ...Comments }}"))
            .collect::<Vec<_>>()
            .concat();
        if issues.is_empty() {
            return Ok(BTreeMap::new());
        }
        let query = format!(
            "query($owner: String!, $name: String!) {{ \
             repository(owner: $owner, name: $name) {{{issues} }} }} {COMMENTS_FRAGMENT}"
        );
        let variables = serde_json::json!({ "owner": owner, "name": name });
        let data = self
            .installation_graphql::<IssuesData>(installation_id, &query, variables, || {
                format!("list the comments of issues of {full_name}")
            })
            .await?;
        Ok(data
            .and_then(|data| data.repository)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(alias, issue)| {
                let number = alias.strip_prefix('i')?.parse().ok()?;
                let nodes = issue?.comments.nodes;
                let complete = comment_counts.get(&number) == Some(&(nodes.len() as u64));
                let comments = nodes
                    .into_iter()
                    .map(ListedComment::into_rest_comment)
                    .collect::<Option<_>>()?;
                complete.then_some((number, comments))
            })
            .collect())
    }

    pub(crate) async fn issue_comments(
        &self,
        installation_id: u64,
        full_name: &str,
        issue_number: u64,
    ) -> Result<Option<Vec<GitHubIssueComment>>, ApiError> {
        Ok(self
            .installation_pages::<Vec<IssueComment>, _>(
                installation_id,
                &format!("/repos/{full_name}/issues/{issue_number}/comments"),
                "/repos/{owner}/{repo}/issues/{issue_number}/comments",
                |page| page,
            )
            .await?
            .map(|comments| {
                comments
                    .into_iter()
                    .map(|comment| GitHubIssueComment {
                        id: comment.id,
                        author: github_account(comment.user),
                        body: comment.body.unwrap_or_default(),
                        source_url: comment.html_url,
                        created_at_unix: parse_time(&comment.created_at),
                    })
                    .collect()
            }))
    }
}
