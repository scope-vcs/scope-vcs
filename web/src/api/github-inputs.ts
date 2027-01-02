import type {
  ConnectRepoGitHubInput,
  GitHubSetupInput,
  ImportGitHubRepositoryInput,
  RepoGitHubAuthorizeInput,
  RepoGitHubWorkflowJobLogInput,
  RepoGitHubWorkflowRunInput,
  RepoGitHubWorkflowRunsInput,
  RunActionInput,
  SetRepoGitHubMainPublicationInput,
  SetRepoGitHubMainSyncInput,
  SetRepoGitHubRequiredChecksInput,
  SetRepoGitHubReviewBotsInput,
  SetRepoGitHubReviewBotPullRequestsInput,
  SetRepoGitHubReviewRequestCommentInput,
  SetRepoGitHubRunImportCountInput,
  StartRepoGitHubIssueImportInput,
} from './types'
import { parseRepoParams, requiredText } from './input-primitives'
import { parseViewId } from './repo-views'

export const GITHUB_RUN_IMPORT_MAX_COUNT = 1000
export const REVIEW_REQUEST_COMMENT_MAX_CHARS = 500

const SETUP_INCOMPLETE = 'GitHub did not send everything needed to finish connecting. Start again.'

export function parseGitHubSetupInput(input: unknown): GitHubSetupInput {
  const data = input as Partial<GitHubSetupInput> | null
  return {
    state: requiredText(data?.state, SETUP_INCOMPLETE),
    code: requiredText(data?.code, SETUP_INCOMPLETE),
  }
}

export function parseGitHubAuthorizeInput(input: unknown): { web_origin: string | null } {
  const origin = (input as { web_origin?: unknown } | null)?.web_origin
  return { web_origin: typeof origin === 'string' && origin ? origin : null }
}

export function parseRepoGitHubAuthorizeInput(input: unknown): RepoGitHubAuthorizeInput {
  return { ...parseRepoParams(input), ...parseGitHubAuthorizeInput(input) }
}

export function parseImportGitHubRepositoryInput(input: unknown): ImportGitHubRepositoryInput {
  const data = input as Partial<ImportGitHubRepositoryInput> | null
  return {
    grant: requiredText(data?.grant, SETUP_INCOMPLETE),
    github_repository_id: positiveId(data?.github_repository_id, 'Choose a GitHub repository.'),
    name: requiredText(data?.name, 'Enter a repository name.'),
    file_default_zone: data?.file_default_zone === 'public' ? 'public' : 'private',
    acknowledge_public: data?.acknowledge_public === true,
    keep_in_sync: data?.keep_in_sync === true,
    team_view: data?.team_view === true,
    preserve_agent_tools: data?.preserve_agent_tools === true,
  }
}

export function parseConnectRepoGitHubInput(input: unknown): ConnectRepoGitHubInput {
  const params = parseRepoParams(input)
  const data = input as Partial<ConnectRepoGitHubInput>
  return {
    ...params,
    grant: requiredText(data.grant, SETUP_INCOMPLETE),
    github_repository_id: positiveId(data.github_repository_id, 'Choose a GitHub repository.'),
    acknowledge_public: data.acknowledge_public === true,
    run_import_count: runImportCount(data.run_import_count),
  }
}

export function parseSetRepoGitHubRunImportCountInput(input: unknown): SetRepoGitHubRunImportCountInput {
  const params = parseRepoParams(input)
  return { ...params, count: runImportCount((input as Partial<SetRepoGitHubRunImportCountInput>).count) }
}

export function parseStartRepoGitHubIssueImportInput(input: unknown): StartRepoGitHubIssueImportInput {
  const params = parseRepoParams(input)
  const view = (input as Partial<StartRepoGitHubIssueImportInput>).view
  if (typeof view !== 'string' || !view) throw new Error('Choose a view for the imported issues.')
  return { ...params, view: parseViewId(view) }
}

export function parseSetRepoGitHubReviewBotPullRequestsInput(
  input: unknown,
): SetRepoGitHubReviewBotPullRequestsInput {
  const params = parseRepoParams(input)
  const enabled = (input as Partial<SetRepoGitHubReviewBotPullRequestsInput>).enabled
  if (typeof enabled !== 'boolean') throw new Error('Choose whether Scope opens pull requests.')
  return { ...params, enabled }
}

export function parseSetRepoGitHubReviewRequestCommentInput(
  input: unknown,
): SetRepoGitHubReviewRequestCommentInput {
  const params = parseRepoParams(input)
  const comment = (input as Partial<SetRepoGitHubReviewRequestCommentInput>).comment
  if (typeof comment !== 'string') throw new Error('Enter a comment or leave it empty.')
  if (unicodeScalarCount(comment.trim()) > REVIEW_REQUEST_COMMENT_MAX_CHARS) {
    throw new Error(`The comment can be at most ${REVIEW_REQUEST_COMMENT_MAX_CHARS} characters.`)
  }
  return { ...params, comment }
}

export function parseSetRepoGitHubMainPublicationInput(input: unknown): SetRepoGitHubMainPublicationInput {
  const params = parseRepoParams(input)
  const enabled = (input as Partial<SetRepoGitHubMainPublicationInput>).enabled
  if (typeof enabled !== 'boolean') throw new Error('Choose whether to publish main to GitHub.')
  return { ...params, enabled }
}

export function parseSetRepoGitHubMainSyncInput(input: unknown): SetRepoGitHubMainSyncInput {
  const params = parseRepoParams(input)
  const enabled = (input as Partial<SetRepoGitHubMainSyncInput>).enabled
  if (typeof enabled !== 'boolean') throw new Error('Choose whether to sync main from GitHub.')
  const tools = (input as Partial<SetRepoGitHubMainSyncInput>).preserve_agent_tools
  return { ...params, enabled, ...(tools === true && { preserve_agent_tools: true }) }
}

export function parseRepoGitHubWorkflowRunsInput(input: unknown): RepoGitHubWorkflowRunsInput {
  const params = parseRepoParams(input)
  const data = input as Partial<RepoGitHubWorkflowRunsInput>
  return {
    ...params,
    workflow: optionalText(data.workflow, 'Choose a workflow.'),
    after: optionalText(data.after, 'Runs could not continue from there.'),
  }
}

export function parseRepoGitHubWorkflowRunInput(input: unknown): RepoGitHubWorkflowRunInput {
  const held = (input as Partial<RepoGitHubWorkflowRunInput> | null)?.held_log_job_id
  return { ...runInput(input), held_log_job_id: held ? githubId(held, 'held_log_job_id') : null }
}

function runInput(input: unknown): RunActionInput {
  const params = parseRepoParams(input)
  return { ...params, run_id: githubId((input as Partial<RunActionInput>).run_id, 'run_id') }
}

export function parseRepoGitHubWorkflowJobLogInput(input: unknown): RepoGitHubWorkflowJobLogInput {
  const run = runInput(input)
  return { ...run, job_id: githubId((input as Partial<RepoGitHubWorkflowJobLogInput>).job_id, 'job_id') }
}

function githubId(value: unknown, label: string) {
  if (typeof value !== 'string' || !/^\d+$/.test(value)) throw new Error(`${label} must be a GitHub id`)
  return value
}

export function isRunImportCount(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value)
    && value >= 0 && value <= GITHUB_RUN_IMPORT_MAX_COUNT
}

function runImportCount(value: unknown) {
  if (!isRunImportCount(value)) {
    throw new Error(`Choose between 0 and ${GITHUB_RUN_IMPORT_MAX_COUNT} recent runs to import.`)
  }
  return value
}

function optionalText(value: unknown, message: string) {
  if (value === undefined) return undefined
  if (typeof value !== 'string' || !value) throw new Error(message)
  return value
}

export function parseSetRepoGitHubRequiredChecksInput(
  input: unknown,
): SetRepoGitHubRequiredChecksInput {
  const params = parseRepoParams(input)
  const names = (input as Partial<SetRepoGitHubRequiredChecksInput>).names
  if (!Array.isArray(names) || names.some((name) => typeof name !== 'string')) {
    throw new Error('CI requirements must be a list of result names.')
  }
  return { ...params, names }
}

export function parseSetRepoGitHubReviewBotsInput(input: unknown): SetRepoGitHubReviewBotsInput {
  const params = parseRepoParams(input)
  const bots = (input as Partial<SetRepoGitHubReviewBotsInput>).bots
  if (!Array.isArray(bots) || !bots.every(isReviewBot)) {
    throw new Error('Review bots must be a list of GitHub logins.')
  }
  return { ...params, bots: bots.map(({ login, required }) => ({ login, required })) }
}

function positiveId(value: unknown, message: string) {
  if (typeof value !== 'number' || !Number.isSafeInteger(value) || value <= 0) {
    throw new Error(message)
  }
  return value
}

function isReviewBot(value: unknown): value is SetRepoGitHubReviewBotsInput['bots'][number] {
  return typeof value === 'object' && value !== null
    && 'login' in value && typeof value.login === 'string'
    && 'required' in value && typeof value.required === 'boolean'
}

function unicodeScalarCount(value: string) {
  return Array.from(value).length
}
