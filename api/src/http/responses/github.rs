use crate::github::GitHubRepository;
use scope_api_contract::{GitHubCheckConclusion, GitHubCheckStatus, RequestActorSummaryResponse};
use scope_domain::{
    github::check_catalog::{
        GitHubCatalogCheck, GitHubCheckCatalog, GitHubCheckRuns, GitHubWorkflowSummary,
    },
    github::connection::{
        GitHubConnectionStatus, GitHubDisconnectReason, GitHubRepositoryVisibility,
    },
    github::connection_test::{GitHubConnectionTestResult, GitHubConnectionTestStep},
    github::import::GitHubImportState,
    github::issue_import::GitHubIssueImport,
    github::main_sync::GitHubMainSync,
    github::run_import::GitHubRunImport,
    github::workflow_jobs::GitHubWorkflowJob,
    requests::{GitHubPush, GitHubPushState},
    views::ViewId,
};
use scope_postgres::db::{GitHubConnectionRead, GitHubUnlistedReviewBot, GitHubWorkflowRunRead};
use serde::{Deserialize, Serialize};

response_enum!(GitHubImportStateResponse => GitHubImportState {
    Queued, Running, Succeeded, Failed,
});
response_enum!(GitHubConnectionTestStepResponse => GitHubConnectionTestStep {
    Installation, Repository, Permissions,
});
response_enum!(GitHubMainPushStateResponse => GitHubPushState {
    Queued, Running, Succeeded, Failed,
});
response_enum!(GitHubDisconnectReasonResponse => GitHubDisconnectReason {
    AppUninstalled, InstallationSuspended, RepositoryRemoved,
});

api_structs! {
    Serialize GitHubConnectionResponse {
        configured: bool,
        connection: Option<GitHubConnectionDetailsResponse>,
        required_checks: Vec<String>,
        review_bots: Vec<GitHubReviewBotResponse>,
        unlisted_review_bots: Vec<GitHubUnlistedReviewBotResponse>,
        can_confirm_public: bool,
        can_publish_main: bool,
        run_import_count: u32,
        run_import: Option<GitHubRunImportResponse>,
        issue_import_default_view: Option<String>,
        issue_import: Option<GitHubIssueImportResponse>,
    }
    Serialize GitHubIssueImportResponse {
        state: GitHubImportStateResponse,
        view: String,
        imported_count: u32,
        already_imported_count: u32,
        skipped_count: u32,
        error: Option<String>,
        queued_at_unix: u64,
        finished_at_unix: Option<u64>,
    }
    Deserialize StartGitHubIssueImportRequest { view: String }
    Serialize GitHubRunImportResponse {
        state: GitHubImportStateResponse,
        run_count: u32,
        imported_count: u32,
        error: Option<String>,
        queued_at_unix: u64,
        finished_at_unix: Option<u64>,
    }
    Serialize GitHubConnectionTestResponse { results: Vec<GitHubConnectionTestResultResponse> }
    Serialize GitHubConnectionTestResultResponse {
        step: GitHubConnectionTestStepResponse,
        passed: bool,
        message: String,
    }
    Serialize GitHubCheckRunsResponse {
        verdict: GitHubCheckRunsVerdictResponse,
        reason: Option<String>,
    }
    Serialize GitHubChecksResponse {
        workflows: Vec<GitHubWorkflowSummaryResponse>,
        checks: Vec<GitHubCatalogCheckResponse>,
    }
    Serialize GitHubWorkflowSummaryResponse {
        path: String,
        name: String,
        runs: GitHubCheckRunsResponse,
        triggers: Vec<String>,
        runtime_named_jobs: Vec<String>,
    }
    Serialize GitHubCatalogCheckResponse {
        name: String,
        workflow_path: Option<String>,
        runs: Option<GitHubCheckRunsResponse>,
        required_on_github: bool,
        reported_on_main: bool,
    }
    Serialize GitHubWorkflowRunsResponse {
        configured: bool,
        github: Option<GitHubWorkflowRunListResponse>,
    }
    Serialize GitHubWorkflowRunListResponse {
        actions_url: String,
        workflow_runs: Vec<GitHubWorkflowRunResponse>,
        next_cursor: Option<String>,
    }
    Serialize GitHubWorkflowNamesResponse { workflows: Vec<String> }
    Serialize GitHubWorkflowRunResponse {
        id: u64,
        workflow_name: String,
        branch: Option<String>,
        head_oid: String,
        event: String,
        status: GitHubCheckStatus,
        conclusion: Option<GitHubCheckConclusion>,
        html_url: String,
        run_started_at_unix: Option<u64>,
        updated_at_unix: u64,
        request_id: Option<String>,
    }
    Serialize GitHubWorkflowRunDetailResponse {
        run: GitHubWorkflowRunResponse,
        jobs: Vec<GitHubWorkflowJobResponse>,
        jobs_not_read_yet: bool,
        opening_job_id: Option<u64>,
        opening_job_log: Option<GitHubWorkflowJobLogResponse>,
    }
    Serialize GitHubWorkflowJobResponse {
        id: u64,
        name: String,
        status: GitHubCheckStatus,
        conclusion: Option<GitHubCheckConclusion>,
        started_at_unix: Option<u64>,
        completed_at_unix: Option<u64>,
        html_url: String,
        steps: Vec<GitHubWorkflowStepResponse>,
    }
    Serialize GitHubWorkflowStepResponse {
        number: u32,
        name: String,
        status: GitHubCheckStatus,
        conclusion: Option<GitHubCheckConclusion>,
        started_at_unix: Option<u64>,
        completed_at_unix: Option<u64>,
    }
    Deserialize SetGitHubRunImportCountRequest { count: u32 }
    Serialize GitHubReviewBotResponse { login: String, required: bool }
    Serialize GitHubUnlistedReviewBotResponse {
        login: String,
        avatar_url: Option<String>,
        review_count: u64,
        pull_request_count: u64,
        last_skipped_at_unix: u64,
    }
    Deserialize SetGitHubReviewBotsRequest { bots: Vec<GitHubReviewBotRequest> }
    Deserialize GitHubReviewBotRequest { login: String, required: bool }
    Deserialize SetGitHubReviewBotPullRequestsRequest { enabled: bool }
    Deserialize SetGitHubReviewRequestCommentRequest { comment: String }
    Deserialize SetGitHubRequiredChecksRequest { names: Vec<String> }
    Serialize GitHubConnectionDetailsResponse {
        github_full_name: String,
        github_url: String,
        connected_by: Option<RequestActorSummaryResponse>,
        connected_at_unix: u64,
        disconnected: Option<GitHubDisconnectionResponse>,
        public_on_github: bool,
        public_confirmed: bool,
        open_review_bot_pull_requests: bool,
        review_request_comment: Option<String>,
        main_publication: GitHubMainPublicationResponse,
        main_sync: Option<GitHubMainSyncResponse>,
    }
    Serialize GitHubMainPublicationResponse {
        enabled: bool,
        latest: Option<GitHubMainPushResponse>,
    }
    Serialize GitHubMainPushResponse {
        state: GitHubMainPushStateResponse,
        commit_oid: String,
        error: Option<String>,
        updated_at_unix: u64,
    }
    Deserialize SetGitHubMainPublicationRequest { enabled: bool }
    Serialize GitHubMainSyncResponse {
        state: GitHubImportStateResponse,
        error: Option<String>,
        conflict_request_id: Option<String>,
        finished_at_unix: Option<u64>,
    }
    Deserialize SetGitHubMainSyncRequest { enabled: bool }
    Serialize GitHubDisconnectionResponse { reason: GitHubDisconnectReasonResponse, at_unix: u64 }
    Serialize GitHubAuthorizeResponse { authorize_url: String }
    Deserialize GitHubSetupRequest { state: String, code: String }
    Serialize GitHubSetupResponse {
        owner_handle: String,
        repo_name: String,
        repositories: Vec<GitHubRepositoryResponse>,
        install_url: String,
        grant: String,
        run_import_count: u32,
    }
    Serialize GitHubRepositoryResponse { id: u64, full_name: String, private: bool }
    Deserialize ConnectGitHubRepositoryRequest {
        grant: String,
        github_repository_id: u64,
        #[serde(default)] acknowledge_public: bool,
        run_import_count: u32,
    }
}

response_enum!(GitHubCheckRunsVerdictResponse { Yes, Maybe, No });

#[derive(Debug, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
#[cfg_attr(feature = "type-export", ts(tag = "state", rename_all = "snake_case"))]
pub(crate) enum GitHubWorkflowJobLogResponse {
    Kept {
        text: String,
        truncated: bool,
        fetched: bool,
    },
    Expired,
    NotRun,
    Pending,
}

#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
pub(crate) struct GitHubAuthorizeRequest {
    #[serde(default)]
    pub(crate) web_origin: Option<String>,
}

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
    }
}
