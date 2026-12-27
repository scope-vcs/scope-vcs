import type { RepoLiveState } from '@/api/types'
import type { RepoChangeEvent } from '@/api/types.generated'
import { useAuth } from '@clerk/tanstack-react-start'
import { useCallback, useEffect, useEffectEvent, useRef } from 'react'
import { perPage } from '../../lib/page-state'
import { onViewerChange } from '../../lib/viewer-state'
import { eventStreamUrlSince, runVisibleRepoEventStream, streamRepoEvents, syncedThrough } from './repo-event-stream'
import { createRepoContentContinuity } from './repo-content-continuity'
import { joinRequestRefreshes } from './repo-refresh-joining'
import { repoResourceScope } from './repo-resource-scope'
import { invalidateRepoResources, rereadLostRepoResources, resyncTopics, topicsOf } from './repo-resource'

const REPO_RETURN_GRACE_MS = 10_000
const departures = perPage(() => new Map<string, { timer: number; throughUnixMs: number }>())
onViewerChange(() => {
  for (const { timer } of departures().values()) window.clearTimeout(timer)
  departures().clear()
})

type RepoChangeListener = (event: RepoChangeEvent) => void
export type SubscribeToRepoChanges = (
  listener: RepoChangeListener,
) => () => void

export function useRepoLiveRefresh(live: RepoLiveState | null) {
  const { getToken, isLoaded, userId } = useAuth()
  const scope = live && isLoaded ? repoResourceScope(live.repo, userId ?? null) : null
  const repoId = live?.repo.id
  const versioned = live?.repo.access.actor !== 'Public'
  const eventStreamUrl = live?.event_stream_url
  const tokenTemplate = live?.clerk_token_template
  const listenersRef = useRef(new Set<RepoChangeListener>())
  const syncedRef = useRef<{ scope: string; throughUnixMs: number } | null>(null)
  const loadedAtUnixMs = useEffectEvent(() => live?.loaded_at_unix_ms ?? 0)
  const currentRepo = useEffectEvent(() => live?.repo ?? null)
  const subscribe = useCallback<SubscribeToRepoChanges>((listener) => {
    listenersRef.current.add(listener)
    return () => listenersRef.current.delete(listener)
  }, [])

  useEffect(() => {
    if (!scope) return
    const departure = departures().get(scope)
    if (departure) {
      window.clearTimeout(departure.timer)
      departures().delete(scope)
      syncedRef.current = { scope, throughUnixMs: departure.throughUnixMs }
    }
    return () => {
      const expire = () => {
        departures().delete(scope)
        invalidateRepoResources(scope, resyncTopics().filter(({ topic }) => topic !== 'summary'))
      }
      const synced = syncedRef.current
      if (synced?.scope !== scope) return expire()
      departures().set(scope, { timer: window.setTimeout(expire, REPO_RETURN_GRACE_MS), throughUnixMs: synced.throughUnixMs })
    }
  }, [scope])

  useEffect(() => {
    if (!repoId || !scope || !eventStreamUrl || !tokenTemplate) {
      return
    }

    const notifyListeners = (event: RepoChangeEvent) => {
      for (const listener of listenersRef.current) {
        try {
          listener(event)
        } catch (error) {
          console.warn('[scope] repository change listener failed', error)
        }
      }
    }
    const resync = () => {
      invalidateRepoResources(scope, resyncTopics({ versioned }))
      notifyListeners({ incarnation_id: 'local-resync', kind: 'Lagged', repo_id: repoId, version: 0 })
    }
    if (syncedRef.current?.scope !== scope) syncedRef.current = { scope, throughUnixMs: loadedAtUnixMs() }
    const synced = syncedRef.current
    const followChange = createRepoContentContinuity(scope)
    const refreshes = joinRequestRefreshes((changes) => invalidateRepoResources(scope, changes))
    const onEvent = (event: RepoChangeEvent) => {
      synced.throughUnixMs = Math.max(synced.throughUnixMs, syncedThrough(event) ?? 0)
      if (event.repo_id === repoId && syncedThrough(event) !== null) rereadLostRepoResources(scope)
      if (event.repo_id === repoId) {
        const repo = currentRepo()
        if (repo) followChange(event, repo)
        refreshes.onEvent(event, topicsOf(event, { versioned }))
      }
      notifyListeners(event)
    }

    const stopStream = runVisibleRepoEventStream({
      connect: (deliver, signal) => streamRepoEvents(
        { event_stream_url: eventStreamUrlSince(eventStreamUrl, synced.throughUnixMs), clerk_token_template: tokenTemplate },
        getToken,
        deliver,
        signal,
      ),
      onEvent,
      resync,
    })
    return () => {
      stopStream()
      refreshes.stop()
    }
  }, [getToken, repoId, scope, eventStreamUrl, tokenTemplate, versioned])

  const acceptedRef = useRef<{ live: RepoLiveState; scope: string } | null>(null)
  useEffect(() => {
    const previous = acceptedRef.current
    acceptedRef.current = live && scope ? { live, scope } : null
    if (!live || !scope || !previous || previous.scope !== scope || previous.live === live) return
    if (previous.live.repo.change_version === live.repo.change_version) {
      invalidateRepoResources(scope, [{ topic: 'requestList' }])
    }
  }, [live, scope])

  return subscribe
}
