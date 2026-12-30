import { createApiClient, clerkApiTokenTemplate, getPublicApiConnection } from '@/api/client'
import { highlightRepoFile } from '@/features/code-render/code-render-server'
import { arrayOf, stripTrailingSlash } from './http'
import { apiPath } from './paths'
import { packRepoFiles, repoFileSummary } from '../features/repo-detail/repo-file-list'
import type { RepositoryVersionSearch } from '../features/repo-detail/repository-version'
import type {
  ReadableRepoSummary,
  RepoFileListPayload,
  RepoLiveState,
  RepoParams,
  RequestParams,
} from './types'
import type {
  RepoSummaryResponse,
  RepositoryReachabilityProfile,
  RepositoryVisibilityWhatIfRequest,
  ViewId,
} from './types.generated'
import { ApiRouteTemplates } from './types.generated'
import {
  HomeResponseValidator,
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

function loadRepoFilesForRequest(
  data: RepoParams & { view: ViewId } & RepositoryVersionSearch,
  signal?: AbortSignal,
) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoFiles, data, repoVersionQuery(data)),
    arrayOf(RepoFileResponseValidator),
    { auth: 'optional', signal },
  )
}

export async function loadRepoFileSummaryForRequest(
  data: RepoParams & { view: ViewId },
  signal?: AbortSignal,
) {
  return repoFileSummary(await loadRepoFilesForRequest(data, signal))
}

export async function loadRepoFileListForRequest(
  data: RepoParams & { view: ViewId } & RepositoryVersionSearch,
  signal?: AbortSignal,
) {
  const files = await loadRepoFilesForRequest(data, signal)

  const publicApi = stripTrailingSlash(getPublicApiConnection('building clone command'))
  return {
    clone_remote_url: `${publicApi}${apiPath(ApiRouteTemplates.gitRepo, { view: data.view, org: data.owner, repo: data.repo })}`,
    packed_files: packRepoFiles(files),
  } satisfies RepoFileListPayload
}

export async function loadRepoLanguagesForRequest(
  data: RepoParams & { view: ViewId },
  signal?: AbortSignal,
) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoLanguages, data, { view: data.view }),
    arrayOf(RepoLanguageResponseValidator),
    { auth: 'optional', signal },
  )
}

export function loadRepoHomeForRequest(data: RepoParams & { shared: boolean }) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoHome, { ...data, target: data.shared ? 'repository' : 'effective' }),
    HomeResponseValidator,
    { auth: 'optional' },
  )
}

export async function loadRepoLiveStateForRequest(data: RepoParams) {
  const loadedAtUnixMs = Date.now()
  const repo = await createApiClient().get(
    apiPath(ApiRouteTemplates.repo, data),
    RepoSummaryResponseValidator,
    { auth: 'optional' },
  )
  return repoLiveState(data, repo, loadedAtUnixMs)
}

export async function loadRepoFileForRequest(
  data: RepoParams & { path: string; view: ViewId } & RepositoryVersionSearch,
  signal?: AbortSignal,
) {
  const file = await createApiClient().get(
    apiPath(ApiRouteTemplates.repoFileContent, data, { ...repoVersionQuery(data), path: data.path }),
    RepoFileContentResponseValidator,
    { auth: 'optional', signal },
  )
  return highlightRepoFile(file, signal)
}

export async function loadRepoDependencyFileForRequest(
  data: RepoDependencyFileInput,
  signal?: AbortSignal,
) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoDependencyFile, data, dependencyFileQuery(data)),
    RepositoryFileDependencyMapResponseValidator,
    { auth: 'required', signal },
  )
}

export async function loadRepoViewDependencyFileForRequest(
  data: RepoDependencyFileInput & { view: ViewId },
  signal?: AbortSignal,
) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoViewDependencyFile, data, dependencyFileQuery(data)),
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
) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoDependencyClosure, data),
    RepositoryViewClosureMatrixResponseValidator,
    { auth: 'required', maxResponseBytes: 8 * 1024 * 1024, signal },
  )
}

export async function loadRepoDependencyProjectionsForRequest(
  data: RepoParams,
  signal?: AbortSignal,
) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoDependencyProjections, data),
    RepositoryDependencyProjectionsResponseValidator,
    { auth: 'required', maxResponseBytes: 8 * 1024 * 1024, signal },
  )
}

export async function loadRepoDependencyReachabilityForRequest(
  data: RepoParams & { path: string; profile: RepositoryReachabilityProfile },
  signal?: AbortSignal,
) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoDependencyReachability, data, { path: data.path, profile: data.profile }),
    RepositoryDependencyReachabilityResponseValidator,
    { auth: 'required', maxResponseBytes: 8 * 1024 * 1024, signal },
  )
}

export async function loadRepoDependencyWhatIfForRequest(
  data: RepoParams & RepositoryVisibilityWhatIfRequest,
  signal?: AbortSignal,
) {
  return createApiClient().post(
    apiPath(ApiRouteTemplates.repoDependencyWhatIf, data),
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
) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoRequestDependencies, data),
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
    event_stream_url: `${publicApi}${apiPath(ApiRouteTemplates.repoEvents, data)}`,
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
