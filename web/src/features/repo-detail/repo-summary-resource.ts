import type { RepoLiveState, RepoParams } from '../../api/types'
import { discardOnRefreshError, RepoResourceUnavailable } from './repo-resource-fetch'
import { createRepoResource } from './repo-resource'
import { repoResourceScopeRepoId } from './repo-resource-scope'

export type RepoSummaryLoadResult = { live: RepoLiveState } | { unavailable: string }

export const repoSummaryResource = createRepoResource<RepoLiveState>({
  name: 'repoSummary',
  invalidatedBy: ['summary'],
  supersedes: ['requestList'],
  keyIn: (scope, { snapshot }) => {
    if (snapshot.value === null) return snapshot.pending ? [] : null
    return snapshot.value.repo.id === repoResourceScopeRepoId(scope) ? [] : null
  },
  affectedBy: ({ version }, _key, { snapshot }) => version === undefined
    || snapshot.value === null
    || snapshot.value.repo.access.actor === 'Public'
    || version > snapshot.value.repo.change_version,
  maxEntries: 8,
  coalesceInvalidations: true,
})

export function repoSummaryIdentity({ owner, repo }: RepoParams) {
  return `${owner}/${repo}`
}

export function acceptRepoSummary(result: RepoSummaryLoadResult) {
  if ('live' in result) return result.live
  throw new RepoResourceUnavailable(result.unavailable)
}

export function retainedRepoSummary(identity: string) {
  const { value, error } = repoSummaryResource.getSnapshot(identity)
  const retained = error === null || !discardOnRefreshError(error)
  return retained ? value : null
}

export function loadRepoSummary(identity: string, load: (signal: AbortSignal) => Promise<RepoLiveState>) {
  const value = retainedRepoSummary(identity)
  if (value) return Promise.resolve(value)
  return repoSummaryResource.load(identity, '', load)
}

export function forgetRepoSummary(identity: string) {
  repoSummaryResource.removeMatching((retained) => retained === identity)
}
