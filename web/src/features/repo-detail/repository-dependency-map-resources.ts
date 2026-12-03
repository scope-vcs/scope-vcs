import type {
  RepositoryDependencyProjectionsResponse,
  RepositoryDependencyReachabilityResponse,
  RepositoryFileDependencyMapResponse,
  RepositoryReachabilityProfile,
  RepositoryRequestDependencyDiffResponse,
  RepositoryViewClosureMatrixResponse,
  RepositoryVisibilityWhatIfResponse,
  RepoSummaryResponse,
  ViewId,
} from '../../api/types.generated'
import { repoResourceKey } from './repo-resource'
import { repoResourceScope } from './repo-resource-scope'
import {
  createRepositoryDependencyResource,
  isUnfinishedDependencyStatus,
  type PollScheduler,
  repositoryDependencyIdentity,
} from './repository-dependency-resource'
import type { ViewFileDependencyResult } from './repository-file-dependencies-model'

export const repositoryDependencyClosureResource =
  createRepositoryDependencyResource<RepositoryViewClosureMatrixResponse>()

export function createRepositoryDependencyProjectionsResource(
  options: { schedulePoll?: PollScheduler } = {},
) {
  return createRepositoryDependencyResource<RepositoryDependencyProjectionsResponse>({
    ...options,
    shouldPoll: (value) =>
      isUnfinishedDependencyStatus(value.status)
      || value.projections.some((projection) => isUnfinishedDependencyStatus(projection.status)),
  })
}

export const repositoryDependencyProjectionsResource = createRepositoryDependencyProjectionsResource()

export const repositoryDependencyFileResource =
  createRepositoryDependencyResource<RepositoryFileDependencyMapResponse>({ maxEntries: 64 })

export const repositoryViewDependencyFileResource =
  createRepositoryDependencyResource<ViewFileDependencyResult>({ maxEntries: 64, retainsAcrossChanges: false })

export const repositoryDependencyReachabilityResource =
  createRepositoryDependencyResource<RepositoryDependencyReachabilityResponse>({ maxEntries: 4 })

export const repositoryRequestDependenciesResource =
  createRepositoryDependencyResource<RepositoryRequestDependencyDiffResponse>({ maxEntries: 32 })

export const repositoryDependencyWhatIfResource =
  createRepositoryDependencyResource<RepositoryVisibilityWhatIfResponse>({ maxEntries: 16 })

export function repositoryDependencyClosureIdentity(repo: RepoSummaryResponse, viewerId: string | null) {
  return repositoryDependencyIdentity(repo, viewerId)
}

export function repositoryDependencyProjectionsIdentity(repo: RepoSummaryResponse, viewerId: string | null) {
  return repositoryDependencyIdentity(repo, viewerId)
}

export function repositoryDependencyFileIdentity(
  repo: RepoSummaryResponse,
  viewerId: string | null,
  path: string,
) {
  const scope = repositoryDependencyIdentity(repo, viewerId)
  return scope === null ? null : repoResourceKey(scope, path)
}

export function repositoryViewDependencyFileIdentity(
  repo: RepoSummaryResponse,
  viewerId: string | null,
  view: ViewId,
  path: string,
) {
  return repoResourceKey(repoResourceScope(repo, viewerId), 'view', view, repo.content_version, path)
}

export function repositoryDependencyReachabilityIdentity(
  repo: RepoSummaryResponse,
  viewerId: string | null,
  profile: RepositoryReachabilityProfile,
) {
  const scope = repositoryDependencyIdentity(repo, viewerId)
  return scope === null ? null : repoResourceKey(scope, 'reachability', profile)
}

export function repositoryRequestDependenciesIdentity(
  repo: RepoSummaryResponse,
  viewerId: string | null,
  requestId: string,
) {
  const scope = repositoryDependencyIdentity(repo, viewerId)
  return scope === null ? null : repoResourceKey(scope, 'request', requestId)
}

export function repositoryDependencyWhatIfIdentity(
  repo: RepoSummaryResponse,
  viewerId: string | null,
  path: string,
  targetZone: string,
) {
  const scope = repositoryDependencyIdentity(repo, viewerId)
  return scope === null ? null : repoResourceKey(scope, 'what-if', path, targetZone)
}
