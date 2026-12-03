import {
  createApiClient,
  clerkApiTokenTemplate,
  getPublicApiConnection,
} from '@/api/client'
import { highlightRepoFile } from '@/features/code-render/code-render-server'
import { arrayOf, stripTrailingSlash } from './http'
import { repoRoute, requestRoute } from './paths'
import type { RepositoryVersionSearch } from '../features/repo-detail/repository-version'
import type { ReadableRepoSummary, RepoContent, RepoLiveState, RepoParams, RequestParams } from './types'
import type {
  RepoLanguageResponse,
  RepoSummaryResponse,
  RepositoryDependencyCheckResponse,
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
import { ApiRouteTemplates, buildApiPath } from './types.generated'
import {
  RepoFileContentResponseValidator,
  RepoFileResponseValidator,
  RepoLanguageResponseValidator,
  RepoSummaryResponseValidator,
  RepositoryDependencyCheckResponseValidator,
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
    `${repoRoute(ApiRouteTemplates.repoFiles, data)}?${repoVersionQuery(data)}`,
    arrayOf(RepoFileResponseValidator),
    { auth: 'optional', signal },
  )

  const publicApi = stripTrailingSlash(getPublicApiConnection('building clone command'))
  const gitPath = buildApiPath(ApiRouteTemplates.gitRepo, {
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
    `${repoRoute(ApiRouteTemplates.repoLanguages, data)}?${new URLSearchParams({ view: data.view })}`,
    arrayOf(RepoLanguageResponseValidator),
    { auth: 'optional', signal },
  )
}

export async function loadRepoLiveStateForRequest(data: RepoParams) {
  const loadedAtUnixMs = Date.now()
  const repo = await createApiClient().get(
    repoRoute(ApiRouteTemplates.repo, data),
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
  const query = repoVersionQuery(data)
  query.set('path', data.path)
  const file = await api.get(
    `${repoRoute(ApiRouteTemplates.repoFileContent, data)}?${query}`,
    RepoFileContentResponseValidator,
    { auth: 'optional', signal },
  )
  return highlightRepoFile(file, signal)
}

export async function loadRepoDependenciesForRequest(
  data: RepoParams,
  signal?: AbortSignal,
): Promise<RepositoryDependencyCheckResponse> {
  return createApiClient().get(
    repoRoute(ApiRouteTemplates.repoDependencies, data),
    RepositoryDependencyCheckResponseValidator,
    { auth: 'required', maxResponseBytes: 8 * 1024 * 1024, signal },
  )
}

export async function loadRepoDependencyFileForRequest(
  data: RepoDependencyFileInput,
  signal?: AbortSignal,
): Promise<RepositoryFileDependencyMapResponse> {
  return createApiClient().get(
    `${repoRoute(ApiRouteTemplates.repoDependencyFile, data)}?${dependencyFileQuery(data)}`,
    RepositoryFileDependencyMapResponseValidator,
    { auth: 'required', signal },
  )
}

export async function loadRepoViewDependencyFileForRequest(
  data: RepoDependencyFileInput & { view: ViewId },
  signal?: AbortSignal,
): Promise<RepositoryViewFileDependencyMapResponse> {
  const route = buildApiPath(ApiRouteTemplates.repoViewDependencyFile, {
    owner: data.owner,
    repo: data.repo,
    view: data.view,
  })
  return createApiClient().get(
    `${route}?${dependencyFileQuery(data)}`,
    RepositoryViewFileDependencyMapResponseValidator,
    { auth: 'optional', signal },
  )
}

function dependencyFileQuery(data: RepoDependencyFileInput) {
  const query = new URLSearchParams({ path: data.path })
  if (data.depth !== undefined) query.set('depth', String(data.depth))
  if (data.limit !== undefined) query.set('limit', String(data.limit))
  return query
}

export async function loadRepoDependencyClosureForRequest(
  data: RepoParams,
  signal?: AbortSignal,
): Promise<RepositoryViewClosureMatrixResponse> {
  return createApiClient().get(
    repoRoute(ApiRouteTemplates.repoDependencyClosure, data),
    RepositoryViewClosureMatrixResponseValidator,
    { auth: 'required', maxResponseBytes: 8 * 1024 * 1024, signal },
  )
}

export async function loadRepoDependencyProjectionsForRequest(
  data: RepoParams,
  signal?: AbortSignal,
): Promise<RepositoryDependencyProjectionsResponse> {
  return createApiClient().get(
    repoRoute(ApiRouteTemplates.repoDependencyProjections, data),
    RepositoryDependencyProjectionsResponseValidator,
    { auth: 'required', maxResponseBytes: 8 * 1024 * 1024, signal },
  )
}

export async function loadRepoDependencyReachabilityForRequest(
  data: RepoParams & { profile: RepositoryReachabilityProfile },
  signal?: AbortSignal,
): Promise<RepositoryDependencyReachabilityResponse> {
  return createApiClient().get(
    `${repoRoute(ApiRouteTemplates.repoDependencyReachability, data)}?${new URLSearchParams({ profile: data.profile })}`,
    RepositoryDependencyReachabilityResponseValidator,
    { auth: 'required', maxResponseBytes: 8 * 1024 * 1024, signal },
  )
}

export async function loadRepoDependencyWhatIfForRequest(
  data: RepoParams & RepositoryVisibilityWhatIfRequest,
  signal?: AbortSignal,
): Promise<RepositoryVisibilityWhatIfResponse> {
  return createApiClient().post(
    repoRoute(ApiRouteTemplates.repoDependencyWhatIf, data),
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
    requestRoute(ApiRouteTemplates.repoRequestDependencies, data),
    RepositoryRequestDependencyDiffResponseValidator,
    { auth: 'required', maxResponseBytes: 8 * 1024 * 1024, signal },
  )
}

function repoVersionQuery({ request, update, view }: { view: ViewId } & RepositoryVersionSearch) {
  const query = new URLSearchParams({ view })
  if (request) query.set('request', request)
  if (update) query.set('update', update)
  return query
}

function repoLiveState(data: RepoParams, repo: RepoSummaryResponse, loadedAtUnixMs: number): RepoLiveState {
  const publicApi = stripTrailingSlash(getPublicApiConnection('building repo event stream URL'))
  return {
    api_url: publicApi,
    clerk_token_template: clerkApiTokenTemplate(),
    event_stream_url: `${publicApi}${repoRoute(ApiRouteTemplates.repoEvents, data)}`,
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
