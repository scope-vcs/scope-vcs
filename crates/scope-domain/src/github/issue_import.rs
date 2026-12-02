use crate::{
    error::DomainError,
    github::{
        connection::{GitHubConnection, GitHubRepositoryVisibility},
        connection_test::{
            GitHubInstallationFacts, GitHubInstallationState, GitHubPermissionLevel,
            missing_permissions_message,
        },
        import::GitHubImportState,
    },
    repository::access::RepositoryAccess,
    views::{ViewId, Views},
};

const REQUIRED_PERMISSIONS: [(&str, GitHubPermissionLevel); 1] =
    [("issues", GitHubPermissionLevel::Read)];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubIssueImport {
    pub repository_id: String,
    pub github_repository_id: u64,
    pub view: ViewId,
    pub state: GitHubImportState,
    pub attempts: u32,
    pub first_ask_number: u64,
    pub progress: GitHubIssueImportProgress,
    pub last_error: Option<String>,
    pub queued_at_unix: u64,
    pub finished_at_unix: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GitHubIssueImportProgress {
    pub imported_count: u32,
    pub already_imported_count: u32,
    pub skipped_count: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitHubIssueImportStep {
    Imported,
    AlreadyImported,
    Skipped,
}

impl GitHubIssueImportProgress {
    pub fn record(&mut self, step: GitHubIssueImportStep) {
        let count = match step {
            GitHubIssueImportStep::Imported => &mut self.imported_count,
            GitHubIssueImportStep::AlreadyImported => &mut self.already_imported_count,
            GitHubIssueImportStep::Skipped => &mut self.skipped_count,
        };
        *count = count.saturating_add(1);
    }

    pub fn restart_reading(&mut self) {
        *self = Self {
            imported_count: self.imported_count,
            ..Self::default()
        };
    }
}

pub fn github_issue_import_view_refusal(views: &Views, view: &ViewId) -> Option<String> {
    views.get(view).is_none().then(|| {
        format!(
            "This repository no longer has the {view} view. Choose another view and import again."
        )
    })
}

pub fn default_github_issue_import_view(connection: &GitHubConnection, views: &Views) -> ViewId {
    match connection.visibility {
        GitHubRepositoryVisibility::Private => views.full().clone(),
        GitHubRepositoryVisibility::Public { .. } => {
            views.anyone().unwrap_or_else(|| views.full()).clone()
        }
    }
}

pub fn start_github_issue_import(
    access: &RepositoryAccess,
    views: &Views,
    connection: Option<&GitHubConnection>,
    current: Option<&GitHubIssueImport>,
    view: ViewId,
    next_ask_number: u64,
    now_unix: u64,
) -> Result<GitHubIssueImport, DomainError> {
    if !access.is_maintainer() {
        return Err(DomainError::forbidden(
            "only repository maintainers can import GitHub issues",
        ));
    }
    let Some(connection) = connection.filter(|connection| connection.is_connected()) else {
        return Err(DomainError::conflict(
            "Connect this repository to GitHub before importing issues.",
        ));
    };
    if views.get(&view).is_none() {
        return Err(DomainError::invalid_input(format!(
            "This repository has no {view} view."
        )));
    }
    if !access.can_read_view(views, &view) {
        return Err(DomainError::forbidden(
            "You can import issues only into a view you read.",
        ));
    }
    if current.is_some_and(|current| {
        current.is_of(connection) && current.state.is_working(current.last_error.as_deref())
    }) {
        return Err(DomainError::conflict("An import is already running."));
    }
    Ok(GitHubIssueImport {
        repository_id: connection.repository_id.clone(),
        github_repository_id: connection.github_repository_id,
        view,
        state: GitHubImportState::Queued,
        attempts: 0,
        first_ask_number: next_ask_number,
        progress: GitHubIssueImportProgress::default(),
        last_error: None,
        queued_at_unix: now_unix,
        finished_at_unix: None,
    })
}

impl GitHubIssueImport {
    pub fn record(&mut self, step: GitHubIssueImportStep, request_ask_number: Option<u64>) {
        let counted_on_an_earlier_attempt = step == GitHubIssueImportStep::AlreadyImported
            && request_ask_number.is_some_and(|number| number >= self.first_ask_number);
        if !counted_on_an_earlier_attempt {
            self.progress.record(step);
        }
    }

    pub fn is_of(&self, connection: &GitHubConnection) -> bool {
        self.github_repository_id == connection.github_repository_id
    }

    pub fn refusal(&self, views: &Views, installation: &GitHubInstallationFacts) -> Option<String> {
        if let Some(refusal) = github_issue_import_view_refusal(views, &self.view) {
            return Some(refusal);
        }
        if installation.state != GitHubInstallationState::Active {
            return Some(
                "The Scope GitHub App can no longer reach this GitHub repository.".to_string(),
            );
        }
        missing_permissions_message(&installation.permissions, &REQUIRED_PERMISSIONS)
            .map(|missing| format!("{missing} Then import again."))
    }
}
