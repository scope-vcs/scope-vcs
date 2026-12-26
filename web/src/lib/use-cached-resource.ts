import { useCallback, useEffect, useLayoutEffect, useSyncExternalStore } from 'react'
import type { CachedResourceStore } from './cached-resource'
import { useRouteFirstPaint } from './route-data'

type CachedResourceState<T extends object> =
  | { error: null; identity: null; status: 'idle'; value: null }
  | { error: null; identity: string; status: 'loading'; value: null }
  | { error: string | null; identity: string; status: 'loaded'; value: T }
  | { error: string; identity: string; status: 'failed'; value: null }

export type CachedResource<T extends object> = CachedResourceState<T> & {
  retry: () => void
  refreshing: boolean
}

export function useCachedResource<T extends object>({
  enabled = true,
  fallbackError,
  identity,
  initialValue,
  load,
  resource,
  version = '',
}: {
  enabled?: boolean
  fallbackError: string
  identity: string | null
  initialValue?: T | null
  load: (signal: AbortSignal) => Promise<T>
  resource: Pick<CachedResourceStore<T>, 'subscribe' | 'getSnapshot' | 'getServerSnapshot' | 'ensure' | 'invalidate' | 'seed'>
  version?: string
}): CachedResource<T> {
  const subscribe = useCallback((listener: () => void) => identity
    ? resource.subscribe(identity, listener)
    : () => {}, [identity, resource])
  const read = useCallback(() => identity
    ? resource.getSnapshot(identity)
    : resource.getServerSnapshot(null), [identity, resource])
  const readServerRendered = useCallback(() => resource.getServerSnapshot(identity), [identity, resource])
  const snapshot = useSyncExternalStore(subscribe, read, readServerRendered)
  const firstPaint = useRouteFirstPaint()
  if (
    firstPaint && enabled && identity && !initialValue
    && snapshot.value === null && snapshot.error === null && !snapshot.pending
  ) {
    throw new Error(`${identity} renders in a route's first paint but its route loader did not load it. Load it in the route loader so the page does not change after it appears.`)
  }

  useLayoutEffect(() => {
    if (enabled && identity && initialValue) resource.seed(identity, initialValue, version)
  }, [enabled, identity, initialValue, resource, version])

  useEffect(() => {
    if (!enabled || !identity) return
    void resource.ensure(identity, version, load)
  }, [enabled, identity, load, resource, snapshot, version])

  const retry = useCallback(() => {
    if (!identity) return
    resource.invalidate(identity)
    if (enabled) void resource.ensure(identity, version, load)
  }, [enabled, identity, load, resource, version])

  const error = snapshot.error !== null ? resourceErrorMessage(snapshot.error, fallbackError) : null
  const state: CachedResourceState<T> = !identity
    ? { error: null, identity: null, status: 'idle', value: null }
    : snapshot.value !== null
      ? { error, identity, status: 'loaded', value: snapshot.value }
      : error
        ? { error, identity, status: 'failed', value: null }
        : { error: null, identity, status: 'loading', value: null }
  return {
    ...state,
    retry,
    refreshing: enabled && identity !== null && (snapshot.pending || snapshot.stale || snapshot.version !== version),
  }
}

export function useRetryOnReconnect(
  { error, retry }: Pick<CachedResource<object>, 'error' | 'retry'>,
) {
  useEffect(() => {
    if (error === null) return
    let retried = false
    const onReconnect = () => {
      if (retried) return
      retried = true
      retry()
    }
    window.addEventListener('focus', onReconnect)
    window.addEventListener('online', onReconnect)
    return () => {
      window.removeEventListener('focus', onReconnect)
      window.removeEventListener('online', onReconnect)
    }
  }, [error, retry])
}

export function resourceErrorMessage(error: unknown, fallback: string) {
  return error instanceof Error && error.message.trim() ? error.message : fallback
}
