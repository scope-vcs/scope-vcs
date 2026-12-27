use crate::{
    error::DomainError, github::run_import::validate_github_run_import_count,
    repository::access::RepositoryAccess, views::Views,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubConnection {
    pub repository_id: String,
    pub installation_id: u64,
    pub github_repository_id: u64,
    pub github_full_name: String,
    pub connected_by: Option<String>,
    pub connected_at_unix: u64,
    pub status: GitHubConnectionStatus,
    pub visibility: GitHubRepositoryVisibility,
    pub review_bots: GitHubReviewBotSettings,
    pub publishes_main: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitHubReviewBotSettings {
    pub open_pull_requests: bool,
    pub review_request_comment: Option<String>,
}

pub const REVIEW_REQUEST_COMMENT_MAX_CHARS: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitHubRepositoryVisibility {
    Private,
    Public { acknowledged: bool },
}

pub const PUBLIC_GITHUB_REPOSITORY_CONFIRMATION: &str = "This GitHub repository is public. \
    Everything Scope pushes there, including private requests and private files, becomes \
    public on GitHub. Confirm that to connect it.";
pub const PRIVATE_REQUESTS_WITHHELD_MESSAGE: &str = "This repository's GitHub repository is now \
    public, so Scope does not send private requests there. A maintainer who can change file \
    visibility can confirm in repository settings that they may become public.";
pub const MAIN_WITHHELD_MESSAGE: &str = "This repository's GitHub repository is now public, \
    so Scope does not publish main there. A maintainer who can change file visibility can \
    confirm in repository settings that every file may become public.";
pub const MAIN_PUBLICATION_OFF_MESSAGE: &str =
    "Publishing main to GitHub was turned off before this push ran.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitHubConnectionStatus {
    Connected,
    Disconnected {
        reason: GitHubDisconnectReason,
        at_unix: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GitHubDisconnectReason {
    AppUninstalled,
    InstallationSuspended,
    RepositoryRemoved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitHubInstallationChange {
    Uninstalled,
    Suspended,
    RepositoriesRemoved(BTreeSet<u64>),
}

pub struct ConnectGitHubRepository {
    pub repository_id: String,
    pub installation_id: u64,
    pub github_repository_id: u64,
    pub github_full_name: String,
    pub github_private: bool,
    pub acknowledge_public: bool,
    pub sends_nothing: bool,
    pub run_import_count: u32,
    pub user_id: String,
    pub now_unix: u64,
}

impl GitHubConnection {
    pub fn is_connected(&self) -> bool {
        self.status == GitHubConnectionStatus::Connected
    }

    pub fn is_connected_to(&self, github_repository_id: u64) -> bool {
        self.is_connected() && self.github_repository_id == github_repository_id
    }

    pub fn may_receive_private_requests(&self) -> bool {
        self.visibility
            != GitHubRepositoryVisibility::Public {
                acknowledged: false,
            }
    }

    pub fn may_receive_main(&self) -> bool {
        self.may_receive_private_requests()
    }

    pub fn main_publication_refusal(&self) -> Option<&'static str> {
        if !self.may_receive_main() {
            Some(MAIN_WITHHELD_MESSAGE)
        } else if !self.publishes_main {
            Some(MAIN_PUBLICATION_OFF_MESSAGE)
        } else {
            None
        }
    }

    pub fn apply_visibility(&mut self, github_private: bool) -> bool {
        let visibility = match (github_private, self.visibility) {
            (true, _) => GitHubRepositoryVisibility::Private,
            (false, GitHubRepositoryVisibility::Private) => GitHubRepositoryVisibility::Public {
                acknowledged: false,
            },
            (false, public) => public,
        };
        let changed = visibility != self.visibility;
        self.visibility = visibility;
        if !self.may_receive_main() {
            self.publishes_main = false;
        }
        changed
    }

    pub fn apply_installation_change(
        &mut self,
        installation_id: u64,
        change: &GitHubInstallationChange,
        now_unix: u64,
    ) -> bool {
        if !self.is_connected() || self.installation_id != installation_id {
            return false;
        }
        let reason = match change {
            GitHubInstallationChange::Uninstalled => GitHubDisconnectReason::AppUninstalled,
            GitHubInstallationChange::Suspended => GitHubDisconnectReason::InstallationSuspended,
            GitHubInstallationChange::RepositoriesRemoved(removed)
                if removed.contains(&self.github_repository_id) =>
            {
                GitHubDisconnectReason::RepositoryRemoved
            }
            GitHubInstallationChange::RepositoriesRemoved(_) => return false,
        };
        self.status = GitHubConnectionStatus::Disconnected {
            reason,
            at_unix: now_unix.max(self.connected_at_unix),
        };
        self.review_bots = GitHubReviewBotSettings::default();
        self.publishes_main = false;
        true
    }
}

pub fn connect_github_repository(
    access: RepositoryAccess,
    current: Option<&GitHubConnection>,
    github_repository_link: Option<&GitHubConnection>,
    command: ConnectGitHubRepository,
) -> Result<GitHubConnection, DomainError> {
    ensure_maintainer(access.clone())?;
    validate_github_run_import_count(command.run_import_count)?;
    if command.installation_id == 0 || command.github_repository_id == 0 {
        return Err(DomainError::invalid_input(
            "GitHub installation and repository ids must be positive",
        ));
    }
    let github_full_name = command.github_full_name.trim();
    if !is_github_full_name(github_full_name) {
        return Err(DomainError::invalid_input(
            "GitHub repository name must look like owner/name",
        ));
    }
    if let Some(link) = github_repository_link
        && link.is_connected()
        && link.repository_id != command.repository_id
    {
        return Err(DomainError::conflict(format!(
            "{github_full_name} is already connected to another Scope repository."
        )));
    }
    if let Some(current) = current
        && current.is_connected()
        && current.github_repository_id != command.github_repository_id
    {
        return Err(DomainError::conflict(format!(
            "This repository is already connected to {}. Disconnect it first.",
            current.github_full_name
        )));
    }
    let visibility = if command.github_private {
        GitHubRepositoryVisibility::Private
    } else {
        ensure_can_publish(access)?;
        if !command.acknowledge_public && !command.sends_nothing {
            return Err(DomainError::conflict(PUBLIC_GITHUB_REPOSITORY_CONFIRMATION));
        }
        GitHubRepositoryVisibility::Public {
            acknowledged: command.acknowledge_public,
        }
    };
    Ok(GitHubConnection {
        repository_id: command.repository_id,
        installation_id: command.installation_id,
        github_repository_id: command.github_repository_id,
        github_full_name: github_full_name.to_string(),
        connected_by: Some(command.user_id),
        connected_at_unix: command.now_unix,
        status: GitHubConnectionStatus::Connected,
        visibility,
        review_bots: GitHubReviewBotSettings::default(),
        publishes_main: false,
    })
}

pub fn acknowledge_public_github_repository(
    access: RepositoryAccess,
    current: Option<&GitHubConnection>,
) -> Result<GitHubConnection, DomainError> {
    ensure_maintainer(access.clone())?;
    ensure_can_publish(access)?;
    let Some(current) = current.filter(|current| current.is_connected()) else {
        return Err(DomainError::not_found(
            "this repository is not connected to GitHub",
        ));
    };
    if current.visibility == GitHubRepositoryVisibility::Private {
        return Err(DomainError::conflict(
            "This repository's GitHub repository is private, so there is nothing to confirm.",
        ));
    }
    Ok(GitHubConnection {
        visibility: GitHubRepositoryVisibility::Public { acknowledged: true },
        ..current.clone()
    })
}

pub fn can_publish_to_github(access: RepositoryAccess) -> bool {
    access.is_maintainer() && access.can_change_file_visibility
}

pub fn can_publish_main_to_github(access: &RepositoryAccess, views: &Views) -> bool {
    access.reads_full_view(views) && can_publish_to_github(access.clone())
}

pub fn set_github_main_publication(
    access: &RepositoryAccess,
    views: &Views,
    current: Option<&GitHubConnection>,
    enabled: bool,
) -> Result<GitHubConnection, DomainError> {
    ensure_maintainer(access.clone())?;
    let Some(current) = current.filter(|current| current.is_connected()) else {
        return Err(DomainError::not_found(
            "this repository is not connected to GitHub",
        ));
    };
    if enabled {
        if !can_publish_main_to_github(access, views) {
            return Err(DomainError::forbidden(
                "Only maintainers who read the full view and can change file visibility can publish main to GitHub.",
            ));
        }
        if !current.may_receive_main() {
            return Err(DomainError::conflict(MAIN_WITHHELD_MESSAGE));
        }
    }
    Ok(GitHubConnection {
        publishes_main: enabled,
        ..current.clone()
    })
}

fn ensure_can_publish(access: RepositoryAccess) -> Result<(), DomainError> {
    if can_publish_to_github(access) {
        Ok(())
    } else {
        Err(DomainError::forbidden(
            "Only maintainers who can change file visibility can send this repository to a public GitHub repository.",
        ))
    }
}

pub fn disconnect_github_repository(
    access: RepositoryAccess,
    current: Option<&GitHubConnection>,
) -> Result<(), DomainError> {
    ensure_maintainer(access)?;
    if current.is_none() {
        return Err(DomainError::not_found(
            "this repository is not connected to GitHub",
        ));
    }
    Ok(())
}

pub fn set_review_bot_pull_requests(
    access: RepositoryAccess,
    current: Option<&GitHubConnection>,
    enabled: bool,
) -> Result<GitHubConnection, DomainError> {
    let mut connection = linked_connection(access, current)?;
    connection.review_bots.open_pull_requests = enabled;
    Ok(connection)
}

pub fn set_review_request_comment(
    access: RepositoryAccess,
    current: Option<&GitHubConnection>,
    comment: &str,
) -> Result<GitHubConnection, DomainError> {
    let mut connection = linked_connection(access, current)?;
    let comment = comment.trim();
    if comment.chars().count() > REVIEW_REQUEST_COMMENT_MAX_CHARS {
        return Err(DomainError::invalid_input(format!(
            "The review request comment can be at most {REVIEW_REQUEST_COMMENT_MAX_CHARS} characters."
        )));
    }
    connection.review_bots.review_request_comment =
        (!comment.is_empty()).then(|| comment.to_string());
    Ok(connection)
}

fn linked_connection(
    access: RepositoryAccess,
    current: Option<&GitHubConnection>,
) -> Result<GitHubConnection, DomainError> {
    ensure_maintainer(access)?;
    current
        .cloned()
        .ok_or_else(|| DomainError::not_found("this repository is not connected to GitHub"))
}

pub const GITHUB_REQUIRED_CHECKS_LIMIT: usize = 50;
const GITHUB_CHECK_NAME_MAX_CHARS: usize = 255;

pub fn set_github_required_checks(
    access: RepositoryAccess,
    names: Vec<String>,
) -> Result<Vec<String>, DomainError> {
    ensure_maintainer(access)?;
    let mut required = Vec::new();
    for name in names {
        let name = name.trim();
        if name.is_empty() {
            return Err(DomainError::invalid_input(
                "CI result names cannot be empty.",
            ));
        }
        if name.chars().count() > GITHUB_CHECK_NAME_MAX_CHARS {
            return Err(DomainError::invalid_input(format!(
                "CI result names can be at most {GITHUB_CHECK_NAME_MAX_CHARS} characters."
            )));
        }
        if !required.iter().any(|existing| existing == name) {
            required.push(name.to_string());
        }
    }
    if required.len() > GITHUB_REQUIRED_CHECKS_LIMIT {
        return Err(DomainError::invalid_input(format!(
            "A repository can require at most {GITHUB_REQUIRED_CHECKS_LIMIT} CI results."
        )));
    }
    Ok(required)
}

pub fn ensure_can_manage_github_connection(access: RepositoryAccess) -> Result<(), DomainError> {
    ensure_maintainer(access)
}

fn ensure_maintainer(access: RepositoryAccess) -> Result<(), DomainError> {
    if access.is_maintainer() {
        Ok(())
    } else {
        Err(DomainError::forbidden(
            "only repository maintainers can manage the GitHub connection",
        ))
    }
}

fn is_github_full_name(name: &str) -> bool {
    let Some((owner, repo)) = name.split_once('/') else {
        return false;
    };
    let part = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    part(owner) && part(repo)
}
