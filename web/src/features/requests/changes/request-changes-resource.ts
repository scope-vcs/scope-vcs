import type { RequestComparisonMode, RequestRevisionListResponse } from '../../../api/types.generated'
import { replaceEqualDeep } from '../../../lib/structural-sharing'
import { affectsRequestKey, createRepoResource, repoResourceKey } from '../../repo-detail/repo-resource'

export const requestChangesResource = createRepoResource<RequestRevisionListResponse>({
  name: 'requestChanges',
  invalidatedBy: ['requestTimeline'],
  affectedBy: affectsRequestKey,
  maxEntries: 48,
  maxWeight: 8 * 1024 * 1024,
  weightOf: (value) => JSON.stringify(value).length * 2,
})

export function requestChangesSelectionIdentity(scope: string, requestId: string, revision?: string, commit?: string, comparison?: RequestComparisonMode) {
  const query = requestChangesQuery({ comparison, commit, revision })
  return repoResourceKey(scope, requestId, query.revision_id ?? '', query.comparison, query.commit_oid ?? '')
}

export function keepUnchangedRevisions(identity: string | null, revisions: RequestRevisionListResponse) {
  return identity ? replaceEqualDeep(requestChangesResource.peek(identity), revisions) : revisions
}

export function retainPinnedRequestChanges(
  scope: string,
  requestId: string,
  pin: { revision?: string; commit?: string; comparison?: RequestComparisonMode },
  revisions: RequestRevisionListResponse,
) {
  const identity = requestChangesSelectionIdentity(scope, requestId, pin.revision, pin.commit, pin.comparison)
  if (!requestChangesResource.isCurrent(identity)) requestChangesResource.write(identity, revisions)
}

export function requestChangesQuery(
  search: { comparison?: RequestComparisonMode; commit?: string; revision?: string },
) {
  const comparison = search.comparison ?? (search.commit ? 'commit' : 'request')
  return {
    comparison,
    commit_oid: comparison === 'commit' ? search.commit : undefined,
    revision_id: search.revision,
  }
}

export type LoadedRequestRevisions = {
  revisions: RequestRevisionListResponse
  viewerId: string | null
}

export function warmRequestChanges({
  identityFor,
  knownScope,
  load,
  resolveTarget,
  signal,
  unchanged,
}: {
  identityFor: (scope: string) => string
  knownScope: string | null
  load: (signal?: AbortSignal) => Promise<LoadedRequestRevisions>
  resolveTarget: () => Promise<{ scope: string; viewerId: string | null } | null>
  signal?: AbortSignal
  unchanged: () => boolean
}) {
  if (signal?.aborted) return Promise.resolve()
  if (knownScope !== null) {
    const identity = identityFor(knownScope)
    return requestChangesResource.isCurrent(identity)
      ? Promise.resolve()
      : requestChangesResource.ensure(identity, '', (nextSignal) => load(nextSignal).then((loaded) => loaded.revisions))
  }
  const started = load(signal)
  void started.catch(() => {})
  return resolveTarget().then((target) => {
    if (signal?.aborted || target === null) return
    const identity = identityFor(target.scope)
    if (requestChangesResource.isCurrent(identity)) return
    return requestChangesResource.ensure(identity, '', async (nextSignal) => {
      if (unchanged()) {
        try {
          const loaded = await started
          if (unchanged() && loaded.viewerId === target.viewerId) return loaded.revisions
        } catch {
          if (!unchanged()) return load(nextSignal).then((loaded) => loaded.revisions)
        }
      }
      return load(nextSignal).then((loaded) => loaded.revisions)
    })
  }, () => {})
}
