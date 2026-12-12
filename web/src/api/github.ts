import { createApiClient, type ApiClient } from '@/api/client'
import type {
  ConnectRepoGitHubInput,
  GitHubSetupInput,
  RepoGitHubAuthorizeInput,
  RepoGitHubWorkflowJobLogInput,
  RepoGitHubWorkflowRunsInput,
  RepoParams,
  RunActionInput,
  SetRepoGitHubMainPublicationInput,
  SetRepoGitHubRequiredChecksInput,
  SetRepoGitHubReviewBotsInput,
  SetRepoGitHubReviewBotPullRequestsInput,
  SetRepoGitHubReviewRequestCommentInput,
  SetRepoGitHubRunImportCountInput,
  StartRepoGitHubIssueImportInput,
} from './types'
import type {
  GitHubAuthorizeResponse,
  GitHubChecksResponse,
  GitHubConnectionResponse,
  GitHubConnectionTestResponse,
  GitHubSetupResponse,
  GitHubWorkflowJobLogResponse,
  GitHubWorkflowRunDetailResponse,
  GitHubWorkflowRunsResponse,
  GitHubWorkflowNamesResponse,
} from './types.generated'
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
} from './validators.generated'

export async function loadRepoGitHubConnectionForRequest(
  data: RepoParams,
  signal?: AbortSignal,
): Promise<GitHubConnectionResponse> {
  return createApiClient().get(
    apiPath('repoGitHub', data),
    GitHubConnectionResponseValidator,
    { auth: 'required', signal },
  )
}

export function currentWebOrigin() {
  return typeof window === 'undefined' ? null : window.location.origin
}

export async function startRepoGitHubAuthorizationForRequest(
  data: RepoGitHubAuthorizeInput,
): Promise<GitHubAuthorizeResponse> {
  return createApiClient().post(
    apiPath('repoGitHubAuthorize', data),
    GitHubAuthorizeResponseValidator,
    { auth: 'required', body: { web_origin: data.web_origin } },
  )
}

export async function completeGitHubSetupForRequest(
  data: GitHubSetupInput,
): Promise<GitHubSetupResponse> {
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
  path: string,
  body?: unknown,
): Promise<GitHubConnectionResponse> {
  return createApiClient()[method](
    path,
    GitHubConnectionResponseValidator,
    { auth: 'required', body },
  )
}

export async function connectRepoGitHubForRequest(data: ConnectRepoGitHubInput) {
  return changeRepoGitHub('post', apiPath('repoGitHub', data), {
    grant: data.grant,
    github_repository_id: data.github_repository_id,
    acknowledge_public: data.acknowledge_public,
    run_import_count: data.run_import_count,
  })
}

export async function setRepoGitHubRequiredChecksForRequest(data: SetRepoGitHubRequiredChecksInput) {
  return changeRepoGitHub('put', apiPath('repoGitHubRequiredChecks', data), { names: data.names })
}

export async function setRepoGitHubReviewBotsForRequest(data: SetRepoGitHubReviewBotsInput) {
  return changeRepoGitHub('put', apiPath('repoGitHubReviewBots', data), { bots: data.bots })
}

export async function setRepoGitHubMainPublicationForRequest(data: SetRepoGitHubMainPublicationInput) {
  return changeRepoGitHub('put', apiPath('repoGitHubMainPublication', data), { enabled: data.enabled })
}

export async function confirmRepoGitHubPublicForRequest(data: RepoParams) {
  return changeRepoGitHub('post', apiPath('repoGitHubPublicConfirmation', data))
}

export async function disconnectRepoGitHubForRequest(data: RepoParams) {
  return changeRepoGitHub('delete', apiPath('repoGitHub', data))
}

export async function testRepoGitHubConnectionForRequest(
  data: RepoParams,
): Promise<GitHubConnectionTestResponse> {
  return createApiClient().post(
    apiPath('repoGitHubConnectionTest', data),
    GitHubConnectionTestResponseValidator,
    { auth: 'required' },
  )
}

export async function loadRepoGitHubChecksForRequest(
  data: RepoParams,
  signal?: AbortSignal,
): Promise<GitHubChecksResponse> {
  return createApiClient().get(
    apiPath('repoGitHubChecks', data),
    GitHubChecksResponseValidator,
    { auth: 'required', signal },
  )
}

export async function setRepoGitHubRunImportCountForRequest(data: SetRepoGitHubRunImportCountInput) {
  return changeRepoGitHub('put', apiPath('repoGitHubRunImport', data), { count: data.count })
}

export async function setRepoGitHubReviewBotPullRequestsForRequest(
  data: SetRepoGitHubReviewBotPullRequestsInput,
) {
  return changeRepoGitHub('put', apiPath('repoGitHubReviewBotPullRequests', data), {
    enabled: data.enabled,
  })
}

export async function setRepoGitHubReviewRequestCommentForRequest(
  data: SetRepoGitHubReviewRequestCommentInput,
) {
  return changeRepoGitHub('put', apiPath('repoGitHubReviewRequestComment', data), {
    comment: data.comment,
  })
}

export async function startRepoGitHubRunImportForRequest(data: RepoParams) {
  return changeRepoGitHub('post', apiPath('repoGitHubRunImport', data))
}

export async function startRepoGitHubIssueImportForRequest(data: StartRepoGitHubIssueImportInput) {
  return changeRepoGitHub('post', apiPath('repoGitHubIssueImport', data), { view: data.view })
}

export async function loadRepoGitHubWorkflowRunsForRequest(
  data: RepoGitHubWorkflowRunsInput,
  api: ApiClient = createApiClient(),
): Promise<GitHubWorkflowRunsResponse> {
  return api.get(
    apiPath('repoGitHubWorkflowRuns', data, { workflow: data.workflow, after: data.after }),
    GitHubWorkflowRunsResponseValidator,
    { auth: 'optional' },
  )
}

export async function loadRepoGitHubWorkflowNamesForRequest(
  data: RepoParams,
  api: ApiClient = createApiClient(),
): Promise<GitHubWorkflowNamesResponse> {
  return api.get(
    apiPath('repoGitHubWorkflowNames', data),
    GitHubWorkflowNamesResponseValidator,
    { auth: 'optional' },
  )
}

export async function loadRepoGitHubWorkflowRunForRequest(
  data: RunActionInput,
): Promise<GitHubWorkflowRunDetailResponse> {
  return createApiClient().get(
    apiPath('repoGitHubWorkflowRun', data),
    GitHubWorkflowRunDetailResponseValidator,
    { auth: 'optional' },
  )
}

export async function loadRepoGitHubWorkflowJobLogForRequest(
  data: RepoGitHubWorkflowJobLogInput,
): Promise<GitHubWorkflowJobLogResponse> {
  return createApiClient().get(
    apiPath('repoGitHubWorkflowJobLog', data),
    GitHubWorkflowJobLogResponseValidator,
    { auth: 'optional' },
  )
}
