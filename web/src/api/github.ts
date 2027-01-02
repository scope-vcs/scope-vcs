import { createApiClient, type ApiClient } from '@/api/client'
import type {
  ConnectRepoGitHubInput,
  GitHubSetupInput,
  ImportGitHubRepositoryInput,
  RepoGitHubAuthorizeInput,
  RepoGitHubWorkflowJobLogInput,
  RepoGitHubWorkflowRunInput,
  RepoGitHubWorkflowRunsInput,
  RepoParams,
  SetRepoGitHubMainPublicationInput,
  SetRepoGitHubMainSyncInput,
  SetRepoGitHubRequiredChecksInput,
  SetRepoGitHubReviewBotsInput,
  SetRepoGitHubReviewBotPullRequestsInput,
  SetRepoGitHubReviewRequestCommentInput,
  SetRepoGitHubRunImportCountInput,
  StartRepoGitHubIssueImportInput,
} from './types'
import { apiPath } from './paths'
import { ApiRouteTemplates } from './types.generated'
import {
  GitHubAuthorizeResponseValidator,
  GitHubChecksResponseValidator,
  GitHubConnectionResponseValidator,
  GitHubConnectionTestResponseValidator,
  GitHubSetupResponseValidator,
  GitHubWorkflowJobLogResponseValidator,
  GitHubWorkflowNamesResponseValidator,
  GitHubWorkflowRunDetailResponseValidator,
  GitHubWorkflowRunsResponseValidator,
  RepoSummaryResponseValidator,
} from './validators.generated'

export async function loadRepoGitHubConnectionForRequest(
  data: RepoParams,
  signal?: AbortSignal,
) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoGitHub, data),
    GitHubConnectionResponseValidator,
    { auth: 'required', signal },
  )
}

export function currentWebOrigin() {
  return typeof window === 'undefined' ? null : window.location.origin
}

export async function startRepoGitHubAuthorizationForRequest(
  data: RepoGitHubAuthorizeInput,
) {
  return createApiClient().post(
    apiPath(ApiRouteTemplates.repoGitHubAuthorize, data),
    GitHubAuthorizeResponseValidator,
    { auth: 'required', body: { web_origin: data.web_origin } },
  )
}

export async function startGitHubImportAuthorizationForRequest(data: { web_origin: string | null }) {
  return createApiClient().post(
    ApiRouteTemplates.githubImportAuthorize,
    GitHubAuthorizeResponseValidator,
    { auth: 'required', body: { web_origin: data.web_origin } },
  )
}

export async function importGitHubRepositoryForRequest(data: ImportGitHubRepositoryInput) {
  return createApiClient().post(
    ApiRouteTemplates.githubImport,
    RepoSummaryResponseValidator,
    { auth: 'required', body: data },
  )
}

export async function completeGitHubSetupForRequest(
  data: GitHubSetupInput,
) {
  return createApiClient().post(
    ApiRouteTemplates.githubSetup,
    GitHubSetupResponseValidator,
    {
      auth: 'required',
      body: { state: data.state, code: data.code },
    },
  )
}

function changeRepoGitHub(
  method: 'delete' | 'post' | 'put',
  template: string,
  data: RepoParams,
  body?: unknown,
) {
  return createApiClient()[method](
    apiPath(template, data),
    GitHubConnectionResponseValidator,
    { auth: 'required', body },
  )
}

export async function connectRepoGitHubForRequest(data: ConnectRepoGitHubInput) {
  return changeRepoGitHub('post', ApiRouteTemplates.repoGitHub, data, {
    grant: data.grant,
    github_repository_id: data.github_repository_id,
    acknowledge_public: data.acknowledge_public,
    run_import_count: data.run_import_count,
  })
}

export async function setRepoGitHubRequiredChecksForRequest(data: SetRepoGitHubRequiredChecksInput) {
  return changeRepoGitHub('put', ApiRouteTemplates.repoGitHubRequiredChecks, data, { names: data.names })
}

export async function setRepoGitHubReviewBotsForRequest(data: SetRepoGitHubReviewBotsInput) {
  return changeRepoGitHub('put', ApiRouteTemplates.repoGitHubReviewBots, data, { bots: data.bots })
}

export async function setRepoGitHubMainPublicationForRequest(data: SetRepoGitHubMainPublicationInput) {
  return changeRepoGitHub('put', ApiRouteTemplates.repoGitHubMainPublication, data, { enabled: data.enabled })
}

export async function setRepoGitHubMainSyncForRequest(data: SetRepoGitHubMainSyncInput) {
  return changeRepoGitHub('put', ApiRouteTemplates.repoGitHubMainSync, data, { enabled: data.enabled, preserve_agent_tools: data.preserve_agent_tools })
}

export async function confirmRepoGitHubPublicForRequest(data: RepoParams) {
  return changeRepoGitHub('post', ApiRouteTemplates.repoGitHubPublicConfirmation, data)
}

export async function disconnectRepoGitHubForRequest(data: RepoParams) {
  return changeRepoGitHub('delete', ApiRouteTemplates.repoGitHub, data)
}

export async function testRepoGitHubConnectionForRequest(
  data: RepoParams,
) {
  return createApiClient().post(
    apiPath(ApiRouteTemplates.repoGitHubConnectionTest, data),
    GitHubConnectionTestResponseValidator,
    { auth: 'required' },
  )
}

export async function loadRepoGitHubChecksForRequest(
  data: RepoParams,
  signal?: AbortSignal,
) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoGitHubChecks, data),
    GitHubChecksResponseValidator,
    { auth: 'required', signal },
  )
}

export async function setRepoGitHubRunImportCountForRequest(data: SetRepoGitHubRunImportCountInput) {
  return changeRepoGitHub('put', ApiRouteTemplates.repoGitHubRunImport, data, { count: data.count })
}

export async function setRepoGitHubReviewBotPullRequestsForRequest(
  data: SetRepoGitHubReviewBotPullRequestsInput,
) {
  return changeRepoGitHub('put', ApiRouteTemplates.repoGitHubReviewBotPullRequests, data, {
    enabled: data.enabled,
  })
}

export async function setRepoGitHubReviewRequestCommentForRequest(
  data: SetRepoGitHubReviewRequestCommentInput,
) {
  return changeRepoGitHub('put', ApiRouteTemplates.repoGitHubReviewRequestComment, data, {
    comment: data.comment,
  })
}

export async function startRepoGitHubRunImportForRequest(data: RepoParams) {
  return changeRepoGitHub('post', ApiRouteTemplates.repoGitHubRunImport, data)
}

export async function startRepoGitHubIssueImportForRequest(data: StartRepoGitHubIssueImportInput) {
  return changeRepoGitHub('post', ApiRouteTemplates.repoGitHubIssueImport, data, { view: data.view })
}

export async function loadRepoGitHubWorkflowRunsForRequest(
  data: RepoGitHubWorkflowRunsInput,
  api: ApiClient = createApiClient(),
) {
  return api.get(
    apiPath(ApiRouteTemplates.repoGitHubWorkflowRuns, data, { workflow: data.workflow, after: data.after }),
    GitHubWorkflowRunsResponseValidator,
    { auth: 'optional' },
  )
}

export async function loadRepoGitHubWorkflowNamesForRequest(
  data: RepoParams,
  api: ApiClient = createApiClient(),
) {
  return api.get(
    apiPath(ApiRouteTemplates.repoGitHubWorkflowNames, data),
    GitHubWorkflowNamesResponseValidator,
    { auth: 'optional' },
  )
}

export async function loadRepoGitHubWorkflowRunForRequest(
  data: RepoGitHubWorkflowRunInput,
) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoGitHubWorkflowRun, data, { held_log_job_id: data.held_log_job_id }),
    GitHubWorkflowRunDetailResponseValidator,
    { auth: 'optional' },
  )
}

export async function loadRepoGitHubWorkflowJobLogForRequest(
  data: RepoGitHubWorkflowJobLogInput,
) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoGitHubWorkflowJobLog, data),
    GitHubWorkflowJobLogResponseValidator,
    { auth: 'optional' },
  )
}
