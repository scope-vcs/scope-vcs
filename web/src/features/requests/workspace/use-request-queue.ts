import { useCallback, useEffect } from 'react'
import { useCachedResource } from '@/lib/use-cached-resource'
import { invalidateRepoResources } from '../../repo-detail/repo-resource'
import { nextRequestAttentionAt } from './request-list-model'
import { refreshRequestQueue, requestQueueResource, type LoadRequestQueuePage } from './request-queue-cache'

export function useRequestQueue(
  scope: string | null,
  identity: string | null,
  version: string,
  loadPage: LoadRequestQueuePage,
  enabled = true,
) {
  const load = useCallback((signal: AbortSignal) => refreshRequestQueue(identity, loadPage, signal), [identity, loadPage])
  const current = useCachedResource({ enabled, identity, version, load, resource: requestQueueResource, fallbackError: 'Could not load requests.' })
  const expiry = current.value ? nextRequestAttentionAt(current.value.pages) : null
  useEffect(() => {
    if (!scope || !identity || expiry === null) return
    const delay = Math.max(0, expiry * 1000 - Date.now()) + 100
    const timer = window.setTimeout(
      () => invalidateRepoResources(scope, [{ topic: 'requestList' }]),
      Math.min(delay, 2_147_483_647),
    )
    return () => window.clearTimeout(timer)
  }, [expiry, identity, scope])
  return current
}
