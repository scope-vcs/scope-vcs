import { useCallback, useEffect, useMemo, useSyncExternalStore } from 'react'
import type { RepoParams } from '@/api/types'
import type { ViewId } from '@/api/types.generated'
import { requestQueueLoaders } from '@/routes/-request-workspace-actions'
import { requestStateIdentity, requestStateResource } from '../detail/request-state-resource'
import { useCachedResource } from '@/lib/use-cached-resource'
import { invalidateRepoResources } from '../../repo-detail/repo-resource'
import { nextRequestAttentionAt, REQUEST_QUEUE_SECTION_ORDER, requestQueueSelectionId, type RequestQueuePages } from './request-list-model'
import { refreshRequestQueue, requestQueueIdentity, requestQueueResource, type RequestQueueLoaders } from './request-queue-cache'

export const QUEUE_SEARCH_LIMIT = 200

export function useRequestQueue(
  scope: string | null,
  identity: string | null,
  version: string,
  loaders: RequestQueueLoaders,
  enabled = true,
) {
  const load = useCallback((signal: AbortSignal) => refreshRequestQueue(identity, loaders, signal), [identity, loaders])
  const current = useCachedResource({ enabled, identity, version, load, resource: requestQueueResource, fallbackError: 'Could not load requests.' })
  const expiry = current.value ? nextRequestAttentionAt(current.value.pages) : null
  useEffect(() => {
    if (!enabled || !scope || !identity || expiry === null) return
    const delay = Math.max(0, expiry * 1000 - Date.now()) + 100
    const timer = window.setTimeout(
      () => invalidateRepoResources(scope, [{ topic: 'requestList' }]),
      Math.min(delay, 2_147_483_647),
    )
    return () => window.clearTimeout(timer)
  }, [enabled, expiry, identity, scope])
  return current
}

function findItem(pages: RequestQueuePages | undefined, requestId?: string) {
  if (!pages || !requestId) return null
  for (const section of REQUEST_QUEUE_SECTION_ORDER) {
    const item = pages[section].requests.find((row) => row.request.id === requestId)
    if (item) return item
  }
  return null
}

export function useSelectedQueueItem(
  pages: RequestQueuePages | undefined,
  selectedId: string | undefined,
  scope: string | null,
  params: RepoParams,
  view: ViewId,
  version: string,
  searchMissing: boolean,
  visiblePages?: RequestQueuePages,
) {
  const item = findItem(pages, selectedId) ?? findItem(visiblePages, selectedId)
  const key = selectedId && scope ? requestStateIdentity(scope, selectedId) : null
  const current = useSyncExternalStore(
    useCallback((notify) => key ? requestStateResource.subscribe(key, notify) : () => {}, [key]),
    () => key ? requestStateResource.peek(key) : null,
    () => requestStateResource.getServerSnapshot(key).value,
  )
  const detail = current?.state?.detail
  const request = detail?.request
  const missing = searchMissing && !item && pages && (
    pages.active.next_cursor ?? pages.unclaimed.next_cursor ?? pages.set_aside.next_cursor ??
    (requestQueueSelectionId(pages, selectedId) !== selectedId)
  )
  const search = missing && request?.state === 'Open' ? Array.from(request.title).slice(0, QUEUE_SEARCH_LIMIT).join('') : null
  const identity = scope && search ? requestQueueIdentity(scope, view, search) : null
  const load = useMemo(() => requestQueueLoaders(params, view, search), [params, view, search])
  const narrowed = useRequestQueue(scope, identity, version, load)
  return { selected: item ?? findItem(narrowed.value?.pages, selectedId), detail, childrenError: current?.childrenError }
}
