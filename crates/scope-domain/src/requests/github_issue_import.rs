use super::{
    OpenRequestFromAskFacts, OpenRequestFromAskInput, REQUEST_ASK_TEXT_MAX_BYTES,
    REQUEST_TITLE_MAX_BYTES, Request, RequestAsk, RequestAskOrigin, RequestDiscussion,
    RequestEvent, StartRequestMutation,
    github_review_import::{ImportGitHubDiscussionInput, github_comment_body, github_discussion},
    open_request_from_ask,
};
use crate::{
    error::{DomainError, DomainErrorKind},
    github::{
        account::GitHubAccount,
        issue_import::{GitHubIssueImportStep, github_issue_import_view_refusal},
    },
    views::{ViewId, Views},
};
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

pub fn github_issue_comment_client_id(comment_id: u64) -> String {
    format!("github:issue-comment:{comment_id}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubIssue {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub author: GitHubAccount,
    pub source_url: String,
    pub created_at_unix: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubIssueComment {
    pub id: u64,
    pub author: GitHubAccount,
    pub body: String,
    pub source_url: String,
    pub created_at_unix: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct ImportGitHubIssueInput {
    pub request_id: String,
    pub repo_id: String,
    pub view: ViewId,
    pub ask_number: u64,
    pub started_event_id: String,
    pub discussion_ids: Vec<String>,
    pub now_unix: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedGitHubIssue {
    pub request: Request,
    pub started: RequestEvent,
    pub discussions: Vec<RequestDiscussion>,
    pub accounts: Vec<GitHubAccount>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitHubIssueImportResult {
    Imported(Box<ImportedGitHubIssue>),
    AlreadyImported,
    Skipped { reason: String },
}

impl GitHubIssueImportResult {
    pub fn step(&self) -> GitHubIssueImportStep {
        match self {
            Self::Imported(_) => GitHubIssueImportStep::Imported,
            Self::AlreadyImported => GitHubIssueImportStep::AlreadyImported,
            Self::Skipped { .. } => GitHubIssueImportStep::Skipped,
        }
    }

    fn skipped(reason: impl Into<String>) -> Self {
        Self::Skipped {
            reason: reason.into(),
        }
    }
}

pub fn import_github_issue(
    facts: OpenRequestFromAskFacts,
    issue: GitHubIssue,
    comments: Vec<GitHubIssueComment>,
    input: ImportGitHubIssueInput,
    views: &Views,
) -> Result<GitHubIssueImportResult, DomainError> {
    if let Some(refusal) = github_issue_import_view_refusal(views, &input.view) {
        return Err(DomainError::conflict(refusal));
    }
    if facts.github_issue_has_request {
        return Ok(GitHubIssueImportResult::AlreadyImported);
    }
    let Some(asked_at_unix) = issue.created_at_unix else {
        return Ok(GitHubIssueImportResult::skipped(
            "GitHub did not say when this issue was opened.",
        ));
    };
    match request_from_issue(facts, issue, asked_at_unix, comments, input, views) {
        Ok(imported) => Ok(GitHubIssueImportResult::Imported(Box::new(imported))),
        Err(error) if error.kind == DomainErrorKind::InvalidInput => {
            Ok(GitHubIssueImportResult::skipped(format!(
                "Scope cannot hold this issue: {}.",
                error.message
            )))
        }
        Err(error) => Err(error),
    }
}

fn request_from_issue(
    facts: OpenRequestFromAskFacts,
    issue: GitHubIssue,
    asked_at_unix: u64,
    mut comments: Vec<GitHubIssueComment>,
    input: ImportGitHubIssueInput,
    views: &Views,
) -> Result<ImportedGitHubIssue, DomainError> {
    let now_unix = input.now_unix;
    let StartRequestMutation {
        mut request,
        event: started,
    } = open_request_from_ask(
        facts,
        OpenRequestFromAskInput {
            id: input.request_id,
            repo_id: input.repo_id,
            title: truncated(issue.title.trim(), REQUEST_TITLE_MAX_BYTES).to_string(),
            ask: RequestAsk {
                number: input.ask_number,
                text_markdown: truncated(&issue.body, REQUEST_ASK_TEXT_MAX_BYTES).to_string(),
                origin: RequestAskOrigin::GitHubIssue {
                    github_account_id: issue.author.id,
                    github_issue_number: issue.number,
                    source_url: issue.source_url,
                },
                asked_at_unix: asked_at_unix.min(now_unix),
            },
            view: input.view,
            event_id: input.started_event_id,
            now_unix,
        },
        views,
    )?;
    comments.sort_by_key(|comment| (comment.created_at_unix.unwrap_or(now_unix), comment.id));
    comments.dedup_by_key(|comment| comment.id);
    let mut accounts = BTreeMap::from([(issue.author.id, issue.author)]);
    let mut discussion_ids = input.discussion_ids.into_iter();
    let mut discussions = Vec::new();
    for comment in comments {
        let Some(body_markdown) = github_comment_body(&comment.body) else {
            continue;
        };
        let id = discussion_ids.next().ok_or_else(|| {
            DomainError::invariant_violation("each imported comment needs a discussion id")
        })?;
        discussions.push(github_discussion(
            &mut request,
            ImportGitHubDiscussionInput {
                id,
                client_discussion_id: github_issue_comment_client_id(comment.id),
                github_account_id: comment.author.id,
                body_markdown,
                source_url: comment.source_url,
                anchor: None,
                created_at_unix: comment.created_at_unix.unwrap_or(now_unix).min(now_unix),
                now_unix,
            },
        )?);
        accounts.insert(comment.author.id, comment.author);
    }
    Ok(ImportedGitHubIssue {
        request,
        started,
        discussions,
        accounts: accounts.into_values().collect(),
    })
}

fn truncated(text: &str, max_bytes: usize) -> &str {
    &text[..text.floor_char_boundary(max_bytes)]
}
