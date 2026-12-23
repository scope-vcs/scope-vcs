use super::GitHubApp;
use super::client::Id;
use crate::error::ApiError;
use hmac::{Hmac, KeyInit, Mac};
use scope_domain::{
    github::connection::GitHubInstallationChange,
    github::connection_test::GitHubInstallationState,
    requests::{CodexReviewState, GitHubBranch},
};
use serde::Deserialize;
use sha2::Sha256;
use std::collections::BTreeSet;

mod reviews;
pub(crate) use reviews::GitHubReviewDelivery;

pub(crate) const GITHUB_SIGNATURE_HEADER: &str = "x-hub-signature-256";
pub(crate) const GITHUB_EVENT_HEADER: &str = "x-github-event";
pub(crate) const GITHUB_DELIVERY_HEADER: &str = "x-github-delivery";

pub(crate) fn signature_matches(secret: &[u8], signature: Option<&str>, body: &[u8]) -> bool {
    let Some(signature) = signature
        .and_then(|value| value.strip_prefix("sha256="))
        .and_then(|value| hex::decode(value).ok())
    else {
        return false;
    };
    #[expect(clippy::expect_used)]
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("HMAC accepts keys of any length");
    mac.update(body);
    mac.verify_slice(&signature).is_ok()
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum GitHubWebhookEvent {
    InstallationChanged {
        installation_id: u64,
        change: GitHubInstallationChange,
    },
    ChecksChanged {
        github_repository_id: u64,
        commit_oid: String,
        workflow_run_id: Option<u64>,
    },
    WorkflowJobChanged {
        github_repository_id: u64,
        job_id: u64,
    },
    RepositoryVisibilityChanged {
        github_repository_id: u64,
    },
    MainPushed {
        github_repository_id: u64,
    },
    ReviewActivity(GitHubReviewDelivery),
    PullRequestChanged {
        github_repository_id: u64,
        request_id: String,
    },
    ReviewStateCommented {
        github_repository_id: u64,
        number: u64,
    },
    Ignored,
}

impl GitHubWebhookEvent {
    pub(crate) fn parse(event: &str, body: &[u8]) -> Result<Self, ApiError> {
        if reviews::EVENTS.contains(&event) {
            return Ok(reviews::parse(event, body)?.map_or(Self::Ignored, Self::ReviewActivity));
        }
        if !matches!(
            event,
            "repository"
                | "push"
                | "pull_request"
                | "issue_comment"
                | "check_run"
                | "check_suite"
                | "workflow_run"
                | "workflow_job"
                | "installation"
                | "installation_repositories"
        ) {
            return Ok(Self::Ignored);
        }
        let payload: Payload = serde_json::from_slice(body).map_err(malformed)?;
        let installation_id = || -> Result<u64, ApiError> {
            Ok(required(payload.installation.as_ref(), "installation")?.id)
        };
        Ok(match event {
            "repository" => match (
                required(payload.action.as_deref(), "action")?,
                payload.repository,
            ) {
                ("publicized" | "privatized", Some(repository)) => {
                    Self::RepositoryVisibilityChanged {
                        github_repository_id: repository.id,
                    }
                }
                _ => Self::Ignored,
            },
            "push" => match payload.repository {
                Some(repository)
                    if payload.git_ref.as_deref() == Some(&GitHubBranch::Main.git_ref()) =>
                {
                    Self::MainPushed {
                        github_repository_id: repository.id,
                    }
                }
                _ => Self::Ignored,
            },
            "pull_request" => match (
                required(payload.action.as_deref(), "action")?,
                payload.repository,
                payload.pull_request,
            ) {
                (
                    "opened" | "closed" | "reopened" | "edited",
                    Some(repository),
                    Some(pull_request),
                ) => match (
                    GitHubBranch::parse(&pull_request.head.name),
                    pull_request.head.repo,
                ) {
                    (Some(GitHubBranch::Request(request_id)), Some(head_repository))
                        if head_repository.id == repository.id =>
                    {
                        Self::PullRequestChanged {
                            github_repository_id: repository.id,
                            request_id,
                        }
                    }
                    _ => Self::Ignored,
                },
                _ => Self::Ignored,
            },
            "issue_comment" => match (
                required(payload.action.as_deref(), "action")?,
                payload.repository,
                payload.issue,
                payload.comment,
            ) {
                ("created" | "edited", Some(repository), Some(issue), Some(comment))
                    if issue.pull_request.is_some()
                        && comment
                            .body
                            .as_deref()
                            .is_some_and(CodexReviewState::appears_in) =>
                {
                    Self::ReviewStateCommented {
                        github_repository_id: repository.id,
                        number: issue.number,
                    }
                }
                _ => Self::Ignored,
            },
            "check_run" | "check_suite" | "workflow_run" => {
                let subject = match event {
                    "check_run" => payload.check_run,
                    "check_suite" => payload.check_suite,
                    _ => payload.workflow_run,
                };
                match (payload.repository, subject) {
                    (Some(repository), Some(subject)) if is_commit_oid(&subject.head_sha) => {
                        Self::ChecksChanged {
                            github_repository_id: repository.id,
                            commit_oid: subject.head_sha,
                            workflow_run_id: subject.id.filter(|_| event == "workflow_run"),
                        }
                    }
                    _ => Self::Ignored,
                }
            }
            "workflow_job" => match (payload.repository, payload.workflow_job) {
                (Some(repository), Some(job)) => Self::WorkflowJobChanged {
                    github_repository_id: repository.id,
                    job_id: job.id,
                },
                _ => Self::Ignored,
            },
            "installation" => {
                let change = match required(payload.action.as_deref(), "action")? {
                    "deleted" => GitHubInstallationChange::Uninstalled,
                    "suspend" => GitHubInstallationChange::Suspended,
                    _ => return Ok(Self::Ignored),
                };
                Self::InstallationChanged {
                    installation_id: installation_id()?,
                    change,
                }
            }
            _ => {
                if required(payload.action.as_deref(), "action")? != "removed" {
                    return Ok(Self::Ignored);
                }
                Self::InstallationChanged {
                    installation_id: installation_id()?,
                    change: GitHubInstallationChange::RepositoriesRemoved(
                        payload
                            .repositories_removed
                            .iter()
                            .map(|repository| repository.id)
                            .collect(),
                    ),
                }
            }
        })
    }
}

pub(crate) async fn confirmed_installation_change(
    app: &GitHubApp,
    installation_id: u64,
    reported: &GitHubInstallationChange,
) -> Result<Option<GitHubInstallationChange>, ApiError> {
    match app.installation(installation_id).await?.state {
        GitHubInstallationState::Uninstalled => Ok(Some(GitHubInstallationChange::Uninstalled)),
        GitHubInstallationState::Suspended => Ok(Some(GitHubInstallationChange::Suspended)),
        GitHubInstallationState::Active => {
            let GitHubInstallationChange::RepositoriesRemoved(removed) = reported else {
                return Ok(None);
            };
            let reachable = app
                .installation_repositories(installation_id)
                .await?
                .into_iter()
                .map(|repository| repository.id)
                .collect::<BTreeSet<_>>();
            let gone = removed
                .difference(&reachable)
                .copied()
                .collect::<BTreeSet<_>>();
            Ok((!gone.is_empty()).then_some(GitHubInstallationChange::RepositoriesRemoved(gone)))
        }
    }
}

#[derive(Deserialize)]
struct Payload {
    action: Option<String>,
    #[serde(rename = "ref")]
    git_ref: Option<String>,
    installation: Option<Id>,
    repository: Option<Id>,
    #[serde(default)]
    repositories_removed: Vec<Id>,
    check_run: Option<ChecksSubject>,
    check_suite: Option<ChecksSubject>,
    workflow_run: Option<ChecksSubject>,
    workflow_job: Option<Id>,
    pull_request: Option<PullRequestSubject>,
    issue: Option<IssueSubject>,
    comment: Option<CommentSubject>,
}

#[derive(Deserialize)]
struct IssueSubject {
    number: u64,
    pull_request: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct CommentSubject {
    body: Option<String>,
}

#[derive(Deserialize)]
struct PullRequestSubject {
    head: PullRequestBranch,
}

#[derive(Deserialize)]
struct PullRequestBranch {
    #[serde(rename = "ref")]
    name: String,
    repo: Option<Id>,
}

#[derive(Deserialize)]
struct ChecksSubject {
    id: Option<u64>,
    head_sha: String,
}

pub(super) fn is_commit_oid(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn required<T>(value: Option<T>, field: &str) -> Result<T, ApiError> {
    value.ok_or_else(|| malformed(format!("missing field `{field}`")))
}

fn malformed(error: impl std::fmt::Display) -> ApiError {
    ApiError::bad_request(format!("malformed GitHub webhook payload: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sign(secret: &[u8], body: &[u8]) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(secret).unwrap();
        mac.update(body);
        format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
    }

    #[test]
    fn only_the_secret_holders_signature_over_this_body_is_accepted() {
        let body = br#"{"action":"deleted"}"#;
        let signature = sign(b"secret", body);
        assert!(signature_matches(b"secret", Some(&signature), body));
        assert!(!signature_matches(b"other", Some(&signature), body));
        assert!(!signature_matches(b"secret", Some(&signature), b"{}"));
        assert!(!signature_matches(b"secret", None, body));
        assert!(!signature_matches(
            b"secret",
            Some(signature.trim_start_matches("sha256=")),
            body
        ));
        assert!(!signature_matches(b"secret", Some("sha256=zz"), body));
    }

    #[test]
    fn installation_events_become_domain_changes() {
        let parse = |event: &str, body: &str| GitHubWebhookEvent::parse(event, body.as_bytes());
        assert_eq!(
            parse(
                "installation",
                r#"{"action":"deleted","installation":{"id":7}}"#
            )
            .unwrap(),
            GitHubWebhookEvent::InstallationChanged {
                installation_id: 7,
                change: GitHubInstallationChange::Uninstalled,
            }
        );
        assert_eq!(
            parse(
                "installation",
                r#"{"action":"suspend","installation":{"id":7}}"#
            )
            .unwrap(),
            GitHubWebhookEvent::InstallationChanged {
                installation_id: 7,
                change: GitHubInstallationChange::Suspended,
            }
        );
        assert_eq!(
            parse(
                "installation_repositories",
                r#"{"action":"removed","installation":{"id":7},
                    "repositories_removed":[{"id":42,"full_name":"octo/repo"}]}"#
            )
            .unwrap(),
            GitHubWebhookEvent::InstallationChanged {
                installation_id: 7,
                change: GitHubInstallationChange::RepositoriesRemoved(BTreeSet::from([42])),
            }
        );
        for (event, body) in [
            (
                "installation",
                r#"{"action":"unsuspend","installation":{"id":7}}"#,
            ),
            (
                "installation",
                r#"{"action":"created","installation":{"id":7}}"#,
            ),
            (
                "installation_repositories",
                r#"{"action":"added","installation":{"id":7}}"#,
            ),
            ("check_run", "{}"),
            ("ping", "not json"),
        ] {
            assert_eq!(parse(event, body).unwrap(), GitHubWebhookEvent::Ignored);
        }
        assert!(parse("installation", "{}").is_err());
    }
}
