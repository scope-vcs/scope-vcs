import type { RequestParams } from '@/api/types'
import type {
  RequestAttachmentLimitsResponse,
  RequestAttachmentListResponse,
  RequestAttachmentResponse,
} from '@/api/types.generated'
import { affectsRequestKey, createRepoResource, repoResourceKey, repoResourceKeyParts } from '../../repo-detail/repo-resource'
import { onViewerChange } from '../../../lib/viewer-state'
import { repoResourceScopeOwner } from '../../repo-detail/repo-resource-scope'

type RequestAttachmentResourceValue = {
  attachments: RequestAttachmentResponse[]
  limits: RequestAttachmentLimitsResponse
  mediaCacheKey: string
}

export const requestAttachmentResource = createRepoResource<RequestAttachmentResourceValue>({
  invalidatedBy: ['requestTimeline', 'requestAttachments'],
  affectedBy: affectsRequestKey,
  maxEntries: 16,
  maxWeight: 8 * 1024 * 1024,
  weightOf: (value) => JSON.stringify(value).length * 2,
})

const MAX_TRACKED_OWNERS = 64
const activeAccessScopes = new Map<string, string>()
onViewerChange(() => activeAccessScopes.clear())

export function activateRequestAttachmentResourceScope(accessScope: string) {
  const owner = repoResourceScopeOwner(accessScope)
  if (!owner) return
  const previous = activeAccessScopes.get(owner)
  if (previous && previous !== accessScope) {
    const inPreviousScope = (identity: string) => repoResourceKeyParts(previous, identity) !== null
    requestAttachmentResource.removeMatching(inPreviousScope)
  }
  activeAccessScopes.delete(owner)
  activeAccessScopes.set(owner, accessScope)
  if (activeAccessScopes.size > MAX_TRACKED_OWNERS) {
    const oldest = activeAccessScopes.keys().next().value
    if (oldest) activeAccessScopes.delete(oldest)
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
  loaders: RequestAttachmentLoaders,
  params: RequestParams,
  signal?: AbortSignal,
): Promise<RequestAttachmentResourceValue> {
  const [list, limits] = await Promise.all([
    loaders.list(params, signal),
    loaders.limits(params, signal),
  ])
  return {
    attachments: list.attachments,
    limits,
    mediaCacheKey: list.media_cache_key,
  }
}

export function warmRequestAttachments(identity: string, load: (signal: AbortSignal) => Promise<RequestAttachmentResourceValue>) {
  void requestAttachmentResource.ensure(identity, '', load)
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
