import type {
  RequestAttachmentLimitsResponse,
  RequestAttachmentResponse,
} from '@/api/types.generated'
import { repoResourceScope } from '@/features/repo-detail/repo-resource-scope'
import { useCachedResource } from '@/lib/use-cached-resource'
import { createContext, type ReactNode, use, useCallback, useEffect, useMemo, useSyncExternalStore } from 'react'
import type { RepoLiveState, RequestParams } from '@/api/types'
import type { RetryAttachmentInput } from './request-attachment-api'
import {
  activateRequestAttachmentResourceScope,
  loadRequestAttachmentValue,
  requestAttachmentResource,
  requestAttachmentResourceIdentity,
  type RequestAttachmentLoaders,
} from './request-attachment-resource'
import type { AttachmentUploadActions } from './request-attachment-upload'
import {
  activateRequestAttachmentDraftScope,
  readRequestAttachmentDraft,
  requestAttachmentDraftKey,
  subscribeRequestAttachmentDraft,
} from './request-attachment-drafts'

export type RequestAttachmentActions = AttachmentUploadActions & RequestAttachmentLoaders & {
  retry: (input: RetryAttachmentInput) => Promise<RequestAttachmentResponse>
}

type RequestAttachmentContextValue = {
  accessScope: string
  actions: RequestAttachmentActions
  attachments: ReadonlyMap<string, RequestAttachmentResponse>
  attachmentsError: string | null
  attachmentsLoading: boolean
  limits: RequestAttachmentLimitsResponse | null
  mediaCacheKey: string | null
  isMaintainer: boolean
  params: RequestParams
  repoId: string
  requestId: string
  viewerId: string
}

const RequestAttachmentContext = createContext<RequestAttachmentContextValue | null>(null)

export function RequestAttachmentProvider({
  actions,
  children,
  live,
  requestId,
  viewerId,
}: {
  actions: RequestAttachmentActions
  children: ReactNode
  live: RepoLiveState
  requestId: string
  viewerId: string
}) {
  const accessScope = repoResourceScope(live.repo, viewerId === 'anonymous' ? null : viewerId)
  const identity = requestAttachmentResourceIdentity(accessScope, requestId)
  useEffect(() => {
    activateRequestAttachmentDraftScope({ accessScope, repoId: live.repo.id, viewerId })
    activateRequestAttachmentResourceScope(accessScope)
  }, [accessScope, live.repo.id, viewerId])
  const params = useMemo(() => ({
    owner: live.repo.owner_handle,
    repo: live.repo.name,
    request_id: requestId,
  }), [live.repo.name, live.repo.owner_handle, requestId])
  const load = useCallback(
    (signal: AbortSignal) => loadRequestAttachmentValue(actions, params, signal),
    [actions, params],
  )
  const resource = useCachedResource({
    fallbackError: 'Attachments could not be loaded.',
    identity,
    load,
    resource: requestAttachmentResource,
  })

  const attachments = useMemo(() => new Map(
    (resource.value?.attachments ?? []).map((attachment) => [attachment.id, attachment]),
  ), [resource.value])
  const value = useMemo<RequestAttachmentContextValue>(() => ({
    accessScope,
    actions,
    attachments,
    attachmentsError: resource.error,
    attachmentsLoading: resource.status === 'loading' || resource.refreshing,
    limits: resource.value?.limits ?? null,
    mediaCacheKey: resource.value?.mediaCacheKey ?? null,
    isMaintainer: live.repo.access.actor !== 'Public',
    params,
    repoId: live.repo.id,
    requestId,
    viewerId,
  }), [
    accessScope,
    actions,
    attachments,
    live.repo.id,
    live.repo.access.actor,
    params,
    requestId,
    resource.error,
    resource.refreshing,
    resource.status,
    resource.value?.limits,
    resource.value?.mediaCacheKey,
    viewerId,
  ])
  return (
    <RequestAttachmentContext.Provider value={value}>
      {children}
    </RequestAttachmentContext.Provider>
  )
}

export function useRequestAttachments() {
  const context = use(RequestAttachmentContext)
  if (!context) throw new Error('request attachment context is unavailable')
  return context
}

export function useReplyDraftSubmission(discussionId: string | null) {
  const context = useRequestAttachments()
  const key = discussionId && requestAttachmentDraftKey({ ...context, target: `reply:${discussionId}` })
  const subscribe = useCallback(
    (listener: () => void) => key ? subscribeRequestAttachmentDraft(key, listener) : () => {},
    [key],
  )
  const read = () => key ? readRequestAttachmentDraft(key).submission?.id ?? null : null
  return useSyncExternalStore(subscribe, read, () => null)
}
