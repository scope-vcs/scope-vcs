import type { ConnectRepoGitHubInput, ImportGitHubRepositoryInput, RepoParams } from '../../api/types'
import type { GitHubRepositoryResponse, GitHubSetupResponse } from '../../api/types.generated'

export type GitHubSetupSearch = {
  code?: string
  error?: string
  state?: string
}

export type GitHubSetupTarget = RepoParams | 'import'
export type GitHubConnectionSetup = GitHubSetupResponse & { repo_name: string }

type GitHubSetupStep =
  | { kind: 'callback'; code: string; state: string }
  | { kind: 'declined' }
  | { kind: 'resume'; target: GitHubSetupTarget }
  | { kind: 'incomplete' }

export const PENDING_GITHUB_TARGET_KEY = 'scope.github-setup.pending-repository'

export function connectsRepository(setup: GitHubSetupResponse): setup is GitHubConnectionSetup {
  return setup.repo_name !== null
}

export function githubSetupTarget(setup: GitHubSetupResponse): GitHubSetupTarget {
  return connectsRepository(setup) ? { owner: setup.owner_handle, repo: setup.repo_name } : 'import'
}

export function githubSetupStep(search: GitHubSetupSearch, pending: GitHubSetupTarget | null): GitHubSetupStep {
  if (search.code && search.state) return { kind: 'callback', code: search.code, state: search.state }
  if (search.error) return { kind: 'declined' }
  if (pending) return { kind: 'resume', target: pending }
  return { kind: 'incomplete' }
}

export function encodePendingGitHubTarget(target: GitHubSetupTarget) {
  return target === 'import' ? JSON.stringify(target) : JSON.stringify({ owner: target.owner, repo: target.repo })
}

export function parsePendingGitHubTarget(value: string | null): GitHubSetupTarget | null {
  if (!value) return null
  try {
    const target: unknown = JSON.parse(value)
    if (target === 'import') return target
    if (typeof target !== 'object' || target === null) return null
    const { owner, repo } = target as Partial<RepoParams>
    return isSegment(owner) && isSegment(repo) ? { owner, repo } : null
  } catch {
    return null
  }
}

function isSegment(value: unknown): value is string {
  return typeof value === 'string' && value.length > 0 && !value.includes('/')
}

export const GITHUB_RETURN_PATH_KEY = 'scope.github-setup.return-path'

export function githubReturnPath(stored: string | null, connected: RepoParams) {
  const base = `/${encodeURIComponent(connected.owner)}/${encodeURIComponent(connected.repo)}`
  if (stored === base) return stored
  const rest = stored?.startsWith(`${base}/`) ? stored.slice(base.length) : null
  const samePage = rest !== null
    && /^(\/[A-Za-z0-9._~%-]+)+$/.test(rest)
    && !rest.split('/').some((segment) => segment === '.' || segment === '..')
  return samePage && rest !== '/settings' ? `${base}${rest}` : `${base}/settings?section=github`
}

export type GitHubImportChoice = {
  approvedPublicId: number | null
  keepInSync: boolean
  teamView: boolean
  trustedToolsRepo: number | null
  name: string
}

export function canImportGitHubRepository(repository: GitHubRepositoryResponse) {
  return !repository.default_branch || repository.default_branch === 'main'
}

export function needsPublicSharingConsent(source: GitHubRepositoryResponse, choice: GitHubImportChoice) {
  return !source.private && choice.keepInSync
}

export function githubImportInput(
  setup: GitHubSetupResponse,
  source: GitHubRepositoryResponse | undefined,
  choice: GitHubImportChoice,
): ImportGitHubRepositoryInput | null {
  const name = choice.name.trim()
  if (!source || !name || !canImportGitHubRepository(source)) return null
  const needsConsent = needsPublicSharingConsent(source, choice)
  if (needsConsent && choice.approvedPublicId !== source.id) return null
  return {
    grant: setup.grant,
    github_repository_id: source.id,
    name,
    file_default_zone: 'private',
    acknowledge_public: needsConsent,
    keep_in_sync: choice.keepInSync,
    team_view: choice.teamView,
    preserve_agent_tools: !choice.keepInSync && choice.trustedToolsRepo === source.id,
  }
}

export function githubConnectionInput(
  setup: GitHubConnectionSetup,
  destination: GitHubRepositoryResponse | undefined,
  approvedPublicId: number | null,
  runImportCount: number | null,
): ConnectRepoGitHubInput | null {
  if (!destination || runImportCount === null) return null
  if (!destination.private && approvedPublicId !== destination.id) return null
  return {
    owner: setup.owner_handle,
    repo: setup.repo_name,
    grant: setup.grant,
    github_repository_id: destination.id,
    acknowledge_public: !destination.private,
    run_import_count: runImportCount,
  }
}
