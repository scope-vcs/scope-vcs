import type { RequestParams } from '@/api/types'
import type {
  RequestAttachmentLimitsResponse,
  RequestAttachmentListResponse,
  RequestAttachmentResponse,
} from '@/api/types.generated'
import { affectsRequestKey, createRepoResource, repoResourceKey, repoResourceKeyParts } from '../../repo-detail/repo-resource'
import { perPage } from '../../../lib/page-state'
import { replaceEqualDeep } from '../../../lib/structural-sharing'
import { onViewerChange } from '../../../lib/viewer-state'
import { repoResourceScopeOwner } from '../../repo-detail/repo-resource-scope'

type RequestAttachmentResourceValue = {
  attachments: RequestAttachmentResponse[]
  limits: RequestAttachmentLimitsResponse
  mediaCacheKey: string
}

export const requestAttachmentResource = createRepoResource<RequestAttachmentResourceValue>({
  name: 'requestAttachment',
  invalidatedBy: ['requestTimeline', 'requestAttachments'],
  affectedBy: affectsRequestKey,
  maxEntries: 16,
  maxWeight: 8 * 1024 * 1024,
  weightOf: (value) => JSON.stringify(value).length * 2,
})

const MAX_TRACKED_OWNERS = 64
const activeAccessScopes = perPage(() => new Map<string, string>())
onViewerChange(() => activeAccessScopes().clear())

export function activateRequestAttachmentResourceScope(accessScope: string) {
  const owner = repoResourceScopeOwner(accessScope)
  if (!owner) return
  const scopes = activeAccessScopes()
  const previous = scopes.get(owner)
  if (previous && previous !== accessScope) {
    const inPreviousScope = (identity: string) => repoResourceKeyParts(previous, identity) !== null
    requestAttachmentResource.removeMatching(inPreviousScope)
  }
  scopes.delete(owner)
  scopes.set(owner, accessScope)
  if (scopes.size > MAX_TRACKED_OWNERS) {
    const oldest = scopes.keys().next().value
    if (oldest) scopes.delete(oldest)
  }
}

export function requestAttachmentResourceIdentity(
  accessScope: string,
  requestId: string,
) {
  return repoResourceKey(accessScope, requestId)
}

export type RequestAttachmentLoaders = {
  list: (input: RequestParams, signal?: AbortSignal) => Promise<RequestAttachmentListResponse>
  limits: (input: RequestParams, signal?: AbortSignal) => Promise<RequestAttachmentLimitsResponse>
}

export async function loadRequestAttachmentValue(
  identity: string,
  loaders: RequestAttachmentLoaders,
  params: RequestParams,
  signal?: AbortSignal,
): Promise<RequestAttachmentResourceValue> {
  const [list, limits] = await Promise.all([
    loaders.list(params, signal),
    loaders.limits(params, signal),
  ])
  return replaceEqualDeep(requestAttachmentResource.peek(identity), {
    attachments: list.attachments,
    limits,
    mediaCacheKey: list.media_cache_key,
  })
}

export function warmRequestAttachments(identity: string, load: (signal: AbortSignal) => Promise<RequestAttachmentResourceValue>) {
  return requestAttachmentResource.ensure(identity, '', load)
}

export function retainRetriedAttachment(accessScope: string, requestId: string, updated: RequestAttachmentResponse) {
  const identity = requestAttachmentResourceIdentity(accessScope, requestId)
  const current = requestAttachmentResource.peek(identity)
  if (!current) return
  requestAttachmentResource.write(identity, {
    ...current,
    attachments: current.attachments.map((value) => value.id === updated.id ? updated : value),
  })
  refreshRequestAttachments(accessScope, requestId)
}

export function refreshRequestAttachments(accessScope: string, requestId: string) {
  requestAttachmentResource.invalidate(
    requestAttachmentResourceIdentity(accessScope, requestId),
  )
}
