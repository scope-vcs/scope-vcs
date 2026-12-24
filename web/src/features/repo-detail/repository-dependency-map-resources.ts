import type {
  RepositoryDependencyProjectionsResponse,
  RepositoryDependencyReachabilityResponse,
  RepositoryFileDependencyMapResponse,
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

function createRepositoryDependencyProjectionsResource(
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
  createRepositoryDependencyResource<RepositoryRequestDependencyDiffResponse>({ invalidatedBy: ['content'], maxEntries: 32 })

export const repositoryDependencyWhatIfResource =
  createRepositoryDependencyResource<RepositoryVisibilityWhatIfResponse>({ maxEntries: 16 })

export function dependencyResourceKey(repo: RepoSummaryResponse, viewerId: string | null, ...parts: string[]) {
  const scope = repositoryDependencyIdentity(repo, viewerId)
  return scope === null ? null : repoResourceKey(scope, ...parts)
}

export function repositoryViewDependencyFileIdentity(
  repo: RepoSummaryResponse,
  viewerId: string | null,
  view: ViewId,
  path: string,
) {
  return repoResourceKey(repoResourceScope(repo, viewerId), 'view', view, repo.content_version, path)
}
