import type {
  RepositoryFileDependencyMapResponse,
  RepositoryViewClosureMatrixResponse,
  RepoSummaryResponse,
} from '../../api/types.generated'
import { repoResourceKey } from './repo-resource'
import {
  createRepositoryDependencyResource,
  repositoryDependencyIdentity,
} from './repository-dependency-resource'

export const repositoryDependencyClosureResource =
  createRepositoryDependencyResource<RepositoryViewClosureMatrixResponse>()

export const repositoryDependencyFileResource =
  createRepositoryDependencyResource<RepositoryFileDependencyMapResponse>({ maxEntries: 64 })

export function repositoryDependencyClosureIdentity(repo: RepoSummaryResponse, viewerId: string | null) {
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
