use crate::github::GitHubRepository;
use scope_api_contract::RequestActorSummaryResponse;
pub(crate) use scope_api_contract::{
    ConnectGitHubRepositoryRequest, GitHubAuthorizeRequest, GitHubAuthorizeResponse,
    GitHubCatalogCheckResponse, GitHubCheckRunsResponse, GitHubCheckRunsVerdictResponse,
    GitHubChecksResponse, GitHubConnectionDetailsResponse, GitHubConnectionResponse,
    GitHubConnectionTestResponse, GitHubConnectionTestResultResponse, GitHubDisconnectionResponse,
    GitHubIssueImportResponse, GitHubMainPublicationResponse, GitHubMainPushResponse,
    GitHubMainSyncResponse, GitHubRepositoryResponse, GitHubReviewBotResponse,
    GitHubRunImportResponse, GitHubSetupRequest, GitHubSetupResponse,
    GitHubUnlistedReviewBotResponse, GitHubWorkflowJobLogResponse, GitHubWorkflowJobResponse,
    GitHubWorkflowNamesResponse, GitHubWorkflowRunDetailResponse, GitHubWorkflowRunListResponse,
    GitHubWorkflowRunResponse, GitHubWorkflowRunsResponse, GitHubWorkflowStepResponse,
    GitHubWorkflowSummaryResponse, ImportGitHubRepositoryRequest, SetGitHubMainPublicationRequest,
    SetGitHubMainSyncRequest, SetGitHubRequiredChecksRequest,
    SetGitHubReviewBotPullRequestsRequest, SetGitHubReviewBotsRequest,
    SetGitHubReviewRequestCommentRequest, SetGitHubRunImportCountRequest,
    StartGitHubIssueImportRequest,
};
use scope_domain::{
    github::check_catalog::{
        GitHubCatalogCheck, GitHubCheckCatalog, GitHubCheckRuns, GitHubWorkflowSummary,
    },
    github::connection::{GitHubConnectionStatus, GitHubRepositoryVisibility},
    github::connection_test::GitHubConnectionTestResult,
    github::issue_import::GitHubIssueImport,
    github::main_sync::GitHubMainSync,
    github::run_import::GitHubRunImport,
    github::workflow_jobs::GitHubWorkflowJob,
    requests::GitHubPush,
    views::ViewId,
};
use scope_postgres::db::{GitHubConnectionRead, GitHubUnlistedReviewBot, GitHubWorkflowRunRead};

pub(crate) fn github_connection_test_response(
    results: Vec<GitHubConnectionTestResult>,
) -> GitHubConnectionTestResponse {
    GitHubConnectionTestResponse {
        results: results
            .into_iter()
            .map(|result| GitHubConnectionTestResultResponse {
                step: result.step.into(),
                passed: result.passed,
                message: result.message,
            })
            .collect(),
    }
}

pub(crate) fn github_checks_response(catalog: GitHubCheckCatalog) -> GitHubChecksResponse {
    GitHubChecksResponse {
        incomplete: catalog.incomplete.then_some(true),
        workflows: catalog
            .workflows
            .into_iter()
            .map(
                |workflow: GitHubWorkflowSummary| GitHubWorkflowSummaryResponse {
                    path: workflow.path,
                    name: workflow.name,
                    runs: check_runs_response(workflow.runs),
                    triggers: workflow.triggers,
                    runtime_named_jobs: workflow.runtime_named_jobs,
                },
            )
            .collect(),
        checks: catalog
            .checks
            .into_iter()
            .map(|check: GitHubCatalogCheck| GitHubCatalogCheckResponse {
                name: check.name,
                workflow_path: check.workflow_path,
                runs: check.runs.map(check_runs_response),
                required_on_github: check.required_on_github,
                reported_on_main: check.reported_on_main,
            })
            .collect(),
    }
}

fn check_runs_response(runs: GitHubCheckRuns) -> GitHubCheckRunsResponse {
    let (verdict, reason) = match runs {
        GitHubCheckRuns::Yes => (GitHubCheckRunsVerdictResponse::Yes, None),
        GitHubCheckRuns::Maybe(reason) => (GitHubCheckRunsVerdictResponse::Maybe, Some(reason)),
        GitHubCheckRuns::No(reason) => (GitHubCheckRunsVerdictResponse::No, Some(reason)),
    };
    GitHubCheckRunsResponse { verdict, reason }
}

pub(crate) fn github_workflow_run_response(
    read: GitHubWorkflowRunRead,
) -> GitHubWorkflowRunResponse {
    let run = read.run;
    GitHubWorkflowRunResponse {
        id: run.github_run_id,
        workflow_name: run.workflow_name,
        branch: run.head_branch,
        head_oid: run.head_oid,
        event: run.event,
        status: run.status.into(),
        conclusion: run.conclusion.map(Into::into),
        html_url: run.html_url,
        run_started_at_unix: run.run_started_at_unix,
        updated_at_unix: run.updated_at_unix,
        request_id: read.request_id,
    }
}

pub(crate) fn github_workflow_job_response(job: GitHubWorkflowJob) -> GitHubWorkflowJobResponse {
    GitHubWorkflowJobResponse {
        id: job.github_job_id,
        name: job.name,
        status: job.status.into(),
        conclusion: job.conclusion.map(Into::into),
        started_at_unix: job.started_at_unix,
        completed_at_unix: job.completed_at_unix,
        html_url: job.html_url,
        steps: job
            .steps
            .into_iter()
            .map(|step| GitHubWorkflowStepResponse {
                number: step.number,
                name: step.name,
                status: step.status.into(),
                conclusion: step.conclusion.map(Into::into),
                started_at_unix: step.started_at_unix,
                completed_at_unix: step.completed_at_unix,
            })
            .collect(),
    }
}

pub(crate) struct GitHubConnectionParts {
    pub(crate) read: Option<GitHubConnectionRead>,
    pub(crate) required_checks: Vec<String>,
    pub(crate) review_bots: Vec<scope_domain::github::review_bots::GitHubReviewBot>,
    pub(crate) unlisted_review_bots: Vec<GitHubUnlistedReviewBot>,
    pub(crate) can_confirm_public: bool,
    pub(crate) can_publish_main: bool,
    pub(crate) main_push: Option<GitHubPush>,
    pub(crate) main_sync: Option<GitHubMainSync>,
    pub(crate) main_conflict_request: Option<String>,
    pub(crate) run_import_count: u32,
    pub(crate) run_import: Option<GitHubRunImport>,
    pub(crate) issue_import_default_view: Option<ViewId>,
    pub(crate) issue_import: Option<GitHubIssueImport>,
}

pub(crate) fn github_connection_response(
    configured: bool,
    parts: GitHubConnectionParts,
) -> GitHubConnectionResponse {
    let read = parts.read.filter(|_| configured);
    let linked = |github_repository_id: u64| {
        read.as_ref()
            .is_some_and(|read| read.connection.github_repository_id == github_repository_id)
    };
    let run_import = parts
        .run_import
        .filter(|import| linked(import.github_repository_id));
    let issue_import = parts
        .issue_import
        .filter(|import| linked(import.github_repository_id));
    let issue_import_default_view = parts
        .issue_import_default_view
        .filter(|_| read.is_some())
        .map(Into::into);
    let main_push = parts
        .main_push
        .filter(|push| linked(push.destination.github_repository_id));
    let main_sync = parts
        .main_sync
        .filter(|sync| linked(sync.github_repository_id))
        .map(|sync| GitHubMainSyncResponse {
            agent_tools_blocked: (sync.ends_after_import
                && !sync.preserve_agent_tools
                && sync.last_error.as_deref()
                    == Some(scope_domain::github::main_sync::GITHUB_AGENT_TOOLS_CONSENT))
            .then_some(true),
            import_paths: None,
            state: sync.state.into(),
            error: sync.last_error,
            conflict_request_id: parts.main_conflict_request,
            finished_at_unix: sync.finished_at_unix,
        });
    let connection = read.map(|read| {
        let connection = read.connection;
        let (public_on_github, public_confirmed) = match connection.visibility {
            GitHubRepositoryVisibility::Private => (false, true),
            GitHubRepositoryVisibility::Public { acknowledged } => (true, acknowledged),
        };
        GitHubConnectionDetailsResponse {
            public_on_github,
            public_confirmed,
            main_publication: GitHubMainPublicationResponse {
                enabled: connection.publishes_main,
                latest: main_push.map(github_main_push_response),
            },
            main_sync,
            github_url: format!("https://github.com/{}", connection.github_full_name),
            github_full_name: connection.github_full_name,
            open_review_bot_pull_requests: connection.review_bots.open_pull_requests,
            review_request_comment: connection.review_bots.review_request_comment,
            connected_by: connection
                .connected_by
                .zip(read.connected_by_handle)
                .map(|(id, handle)| RequestActorSummaryResponse { id, handle }),
            connected_at_unix: connection.connected_at_unix,
            disconnected: match connection.status {
                GitHubConnectionStatus::Connected => None,
                GitHubConnectionStatus::Disconnected { reason, at_unix } => {
                    Some(GitHubDisconnectionResponse {
                        reason: reason.into(),
                        at_unix,
                    })
                }
            },
        }
    });
    GitHubConnectionResponse {
        configured,
        connection,
        required_checks: parts.required_checks,
        review_bots: parts
            .review_bots
            .into_iter()
            .map(|bot| GitHubReviewBotResponse {
                login: bot.login.as_str().to_string(),
                required: bot.required,
            })
            .collect(),
        unlisted_review_bots: parts
            .unlisted_review_bots
            .into_iter()
            .map(|bot| GitHubUnlistedReviewBotResponse {
                login: bot.login,
                avatar_url: bot.avatar_url,
                review_count: bot.review_count,
                pull_request_count: bot.pull_request_count,
                last_skipped_at_unix: bot.last_skipped_at_unix,
            })
            .collect(),
        can_confirm_public: parts.can_confirm_public,
        can_publish_main: parts.can_publish_main,
        run_import_count: parts.run_import_count,
        run_import: run_import.map(github_run_import_response),
        issue_import_default_view,
        issue_import: issue_import.map(github_issue_import_response),
    }
}

fn github_main_push_response(push: GitHubPush) -> GitHubMainPushResponse {
    GitHubMainPushResponse {
        state: push.state.into(),
        commit_oid: push.target_oid.unwrap_or_default(),
        error: push.last_error,
        updated_at_unix: push.updated_at_unix,
    }
}

fn github_run_import_response(import: GitHubRunImport) -> GitHubRunImportResponse {
    GitHubRunImportResponse {
        state: import.state.into(),
        run_count: import.run_count,
        imported_count: import.imported_count,
        error: import.last_error,
        queued_at_unix: import.queued_at_unix,
        finished_at_unix: import.finished_at_unix,
    }
}

fn github_issue_import_response(import: GitHubIssueImport) -> GitHubIssueImportResponse {
    GitHubIssueImportResponse {
        state: import.state.into(),
        view: import.view.into(),
        imported_count: import.progress.imported_count,
        already_imported_count: import.progress.already_imported_count,
        skipped_count: import.progress.skipped_count,
        error: import.last_error,
        queued_at_unix: import.queued_at_unix,
        finished_at_unix: import.finished_at_unix,
    }
}

pub(crate) fn github_repository_response(repository: GitHubRepository) -> GitHubRepositoryResponse {
    GitHubRepositoryResponse {
        id: repository.id,
        full_name: repository.full_name,
        private: repository.private,
        default_branch: repository.default_branch,
    }
}
