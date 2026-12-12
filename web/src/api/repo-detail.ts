import {
  createApiClient,
  clerkApiTokenTemplate,
  getPublicApiConnection,
} from '@/api/client'
import { highlightRepoFile } from '@/features/code-render/code-render-server'
import { arrayOf, stripTrailingSlash } from './http'
import { apiPath } from './paths'
import type { RepositoryVersionSearch } from '../features/repo-detail/repository-version'
import type { ReadableRepoSummary, RepoContent, RepoLiveState, RepoParams, RequestParams } from './types'
import type {
  RepoLanguageResponse,
  RepoSummaryResponse,
  RepositoryDependencyProjectionsResponse,
  RepositoryDependencyReachabilityResponse,
  RepositoryFileDependencyMapResponse,
  RepositoryReachabilityProfile,
  RepositoryRequestDependencyDiffResponse,
  RepositoryViewClosureMatrixResponse,
  RepositoryViewFileDependencyMapResponse,
  RepositoryVisibilityWhatIfRequest,
  RepositoryVisibilityWhatIfResponse,
  ViewId,
} from './types.generated'
import {
  RepoFileContentResponseValidator,
  RepoFileResponseValidator,
  RepoLanguageResponseValidator,
  RepoSummaryResponseValidator,
  RepositoryDependencyProjectionsResponseValidator,
  RepositoryDependencyReachabilityResponseValidator,
  RepositoryFileDependencyMapResponseValidator,
  RepositoryRequestDependencyDiffResponseValidator,
  RepositoryViewClosureMatrixResponseValidator,
  RepositoryViewFileDependencyMapResponseValidator,
  RepositoryVisibilityWhatIfResponseValidator,
} from './validators.generated'

type RepoDependencyFileInput = RepoParams & { path: string; depth?: number; limit?: number }

export async function loadRepoContentForRequest(
  data: RepoParams & { view: ViewId } & RepositoryVersionSearch,
  signal?: AbortSignal,
) {
  const api = createApiClient()
  const files = await api.get(
    apiPath('repoFiles', data, repoVersionQuery(data)),
    arrayOf(RepoFileResponseValidator),
    { auth: 'optional', signal },
  )

  const publicApi = stripTrailingSlash(getPublicApiConnection('building clone command'))
  const gitPath = apiPath('gitRepo', {
    view: data.view,
    org: data.owner,
    repo: data.repo,
  })
  return {
    clone_remote_url: `${publicApi}${gitPath}`,
    files,
  } satisfies RepoContent
}

export async function loadRepoLanguagesForRequest(
  data: RepoParams & { view: ViewId },
  signal?: AbortSignal,
): Promise<RepoLanguageResponse[]> {
  return createApiClient().get(
    apiPath('repoLanguages', data, { view: data.view }),
    arrayOf(RepoLanguageResponseValidator),
    { auth: 'optional', signal },
  )
}

export async function loadRepoLiveStateForRequest(data: RepoParams) {
  const loadedAtUnixMs = Date.now()
  const repo = await createApiClient().get(
    apiPath('repo', data),
    RepoSummaryResponseValidator,
    { auth: 'optional' },
  )
  return repoLiveState(data, repo, loadedAtUnixMs)
}

export async function loadRepoFileForRequest(
  data: RepoParams & { path: string; view: ViewId } & RepositoryVersionSearch,
  signal?: AbortSignal,
) {
  const api = createApiClient()
  const file = await api.get(
    apiPath('repoFileContent', data, { ...repoVersionQuery(data), path: data.path }),
    RepoFileContentResponseValidator,
    { auth: 'optional', signal },
  )
  return highlightRepoFile(file, signal)
}

export async function loadRepoDependencyFileForRequest(
  data: RepoDependencyFileInput,
  signal?: AbortSignal,
): Promise<RepositoryFileDependencyMapResponse> {
  return createApiClient().get(
    apiPath('repoDependencyFile', data, dependencyFileQuery(data)),
    RepositoryFileDependencyMapResponseValidator,
    { auth: 'required', signal },
  )
}

export async function loadRepoViewDependencyFileForRequest(
  data: RepoDependencyFileInput & { view: ViewId },
  signal?: AbortSignal,
): Promise<RepositoryViewFileDependencyMapResponse> {
  return createApiClient().get(
    apiPath('repoViewDependencyFile', data, dependencyFileQuery(data)),
    RepositoryViewFileDependencyMapResponseValidator,
    { auth: 'optional', signal },
  )
}

function dependencyFileQuery({ path, depth, limit }: RepoDependencyFileInput) {
  return { path, depth, limit }
}

export async function loadRepoDependencyClosureForRequest(
  data: RepoParams,
  signal?: AbortSignal,
): Promise<RepositoryViewClosureMatrixResponse> {
  return createApiClient().get(
    apiPath('repoDependencyClosure', data),
    RepositoryViewClosureMatrixResponseValidator,
    { auth: 'required', maxResponseBytes: 8 * 1024 * 1024, signal },
  )
}

export async function loadRepoDependencyProjectionsForRequest(
  data: RepoParams,
  signal?: AbortSignal,
): Promise<RepositoryDependencyProjectionsResponse> {
  return createApiClient().get(
    apiPath('repoDependencyProjections', data),
    RepositoryDependencyProjectionsResponseValidator,
    { auth: 'required', maxResponseBytes: 8 * 1024 * 1024, signal },
  )
}

export async function loadRepoDependencyReachabilityForRequest(
  data: RepoParams & { profile: RepositoryReachabilityProfile },
  signal?: AbortSignal,
): Promise<RepositoryDependencyReachabilityResponse> {
  return createApiClient().get(
    apiPath('repoDependencyReachability', data, { profile: data.profile }),
    RepositoryDependencyReachabilityResponseValidator,
    { auth: 'required', maxResponseBytes: 8 * 1024 * 1024, signal },
  )
}

export async function loadRepoDependencyWhatIfForRequest(
  data: RepoParams & RepositoryVisibilityWhatIfRequest,
  signal?: AbortSignal,
): Promise<RepositoryVisibilityWhatIfResponse> {
  return createApiClient().post(
    apiPath('repoDependencyWhatIf', data),
    RepositoryVisibilityWhatIfResponseValidator,
    {
      auth: 'required',
      body: { moves: data.moves } satisfies RepositoryVisibilityWhatIfRequest,
      maxResponseBytes: 8 * 1024 * 1024,
      signal,
    },
  )
}

export async function loadRepoRequestDependenciesForRequest(
  data: RequestParams,
  signal?: AbortSignal,
): Promise<RepositoryRequestDependencyDiffResponse> {
  return createApiClient().get(
    apiPath('repoRequestDependencies', data),
    RepositoryRequestDependencyDiffResponseValidator,
    { auth: 'required', maxResponseBytes: 8 * 1024 * 1024, signal },
  )
}

function repoVersionQuery({ request, update, view }: { view: ViewId } & RepositoryVersionSearch) {
  return { view, request, update }
}

function repoLiveState(data: RepoParams, repo: RepoSummaryResponse, loadedAtUnixMs: number): RepoLiveState {
  const publicApi = stripTrailingSlash(getPublicApiConnection('building repo event stream URL'))
  return {
    api_url: publicApi,
    clerk_token_template: clerkApiTokenTemplate(),
    event_stream_url: `${publicApi}${apiPath('repoEvents', data)}`,
    loaded_at_unix_ms: loadedAtUnixMs,
    repo: readableRepoSummary(repo),
  }
}

function readableRepoSummary(repo: RepoSummaryResponse): ReadableRepoSummary {
  const { view } = repo.access
  if (view === null) {
    throw new Error(`Repository ${repo.owner_handle}/${repo.name} has no view this reader may open`)
  }
  return { ...repo, access: { ...repo.access, view } }
}
