import type { RequestSummaryResponse } from '@/api/types.generated'
import { useEffect, useSyncExternalStore } from 'react'
import {
  closeRequestTab,
  emptyRequestTabs,
  markRequestTabUnavailable,
  mergeSharedRequestTabs,
  parseSharedRequestTabsSnapshot,
  pinRequestTab,
  refreshRequestTabs,
  removeRequestTabs,
  requestTabMetadata,
  sameSharedRequestTabsSnapshot,
  sharedRequestTabsSnapshot,
  visitRequestTab,
  type RequestTab,
  type RequestTabLocation,
  type RequestTabMetadata,
  type RequestTabsState,
  type RequestTabVisit,
  type SharedRequestTabsSnapshot,
} from './request-tab-model'

const CHANNEL_NAME = 'scope:request-tabs'
const STORAGE_PREFIX = 'scope:request-tabs:'

type SharedRequestTabsMessage = SharedRequestTabsSnapshot & { arrivalId: string | null }

export type RequestTabChannel = Pick<
  BroadcastChannel,
  'addEventListener' | 'close' | 'postMessage' | 'removeEventListener'
>

export type RequestTabEnvironment = {
  storage: Pick<Storage, 'getItem' | 'setItem'> | null
  channel: RequestTabChannel | null
  storageEvents: Pick<Window, 'addEventListener' | 'removeEventListener'> | null
}

export type RequestTabStore = ReturnType<typeof createRequestTabStore>

export function createRequestTabStore(scope: string, environment: RequestTabEnvironment) {
  const key = `${STORAGE_PREFIX}${scope}`
  const listeners = new Set<() => void>()
  const activeClosedListeners = new Set<(next: RequestTab | null) => void>()
  const initialStored = readStored()
  let state = initialStored
    ? mergeSharedRequestTabs(emptyRequestTabs, initialStored, null).state
    : emptyRequestTabs

  function readStored() {
    try {
      const value = environment.storage?.getItem(key)
      return value ? parseMessage(JSON.parse(value)) : null
    } catch {
      return null
    }
  }

  function emit() {
    for (const listener of listeners) listener()
  }

  function emitActiveClosed(next: RequestTab | null) {
    for (const listener of activeClosedListeners) listener(next)
  }

  function publish(snapshot: SharedRequestTabsSnapshot, arrivalId: string | null) {
    const payload: SharedRequestTabsMessage = { ...snapshot, arrivalId }
    try {
      environment.storage?.setItem(key, JSON.stringify(payload))
    } catch {}
    environment.channel?.postMessage({ scope, ...payload })
  }

  function syncFromStorage() {
    const stored = readStored()
    if (!stored) return { changed: false, closedActive: false, nextAfterClose: null as RequestTab | null }
    const merged = mergeSharedRequestTabs(state, stored, null)
    if (merged.changed) state = merged.state
    return {
      changed: merged.changed,
      closedActive: merged.closedActive,
      nextAfterClose: merged.nextAfterClose,
    }
  }

  function update(
    mutate: (current: RequestTabsState) => RequestTabsState,
    { arrivalId = null, notifyActiveClosed = true }: { arrivalId?: string | null; notifyActiveClosed?: boolean } = {},
  ) {
    const synced = syncFromStorage()
    const before = sharedRequestTabsSnapshot(state)
    const next = mutate(state)
    const mutated = next !== state
    if (mutated) {
      state = next
      const snapshot = sharedRequestTabsSnapshot(next)
      if (arrivalId !== null || !sameSharedRequestTabsSnapshot(before, snapshot)) publish(snapshot, arrivalId)
    }
    if (synced.changed || mutated) emit()
    if (notifyActiveClosed && synced.closedActive && state.activeId === (synced.nextAfterClose?.id ?? null)) {
      emitActiveClosed(synced.nextAfterClose)
    }
  }

  function receive(incoming: SharedRequestTabsMessage | null) {
    if (!incoming) return
    const merged = mergeSharedRequestTabs(state, incoming, incoming.arrivalId)
    if (!merged.changed && !merged.needsRepublish) return
    if (merged.changed) {
      state = merged.state
      emit()
    }
    if (merged.needsRepublish) {
      publish(sharedRequestTabsSnapshot(state), null)
    }
    if (merged.closedActive) {
      emitActiveClosed(merged.nextAfterClose)
    }
  }

  function onMessage(event: MessageEvent) {
    const data: unknown = event.data
    if (typeof data === 'object' && data !== null && 'scope' in data && data.scope === scope) {
      receive(parseMessage(data))
    }
  }

  function onStorage(event: StorageEvent) {
    if (event.key !== key || !event.newValue) return
    try {
      receive(parseMessage(JSON.parse(event.newValue)))
    } catch {}
  }

  environment.channel?.addEventListener('message', onMessage)
  if (!environment.channel) environment.storageEvents?.addEventListener('storage', onStorage)

  return {
    getSnapshot: () => state,
    subscribe: (listener: () => void) => {
      listeners.add(listener)
      return () => {
        listeners.delete(listener)
      }
    },
    onActiveClosed: (listener: (next: RequestTab | null) => void) => {
      activeClosedListeners.add(listener)
      return () => {
        activeClosedListeners.delete(listener)
      }
    },
    visit(id: string | null, location: RequestTabLocation, visit: RequestTabVisit) {
      update((current) => visitRequestTab(current, id, location, visit), {
        arrivalId: visit === 'arrival' ? id : null,
        notifyActiveClosed: false,
      })
    },
    pin(id: string) {
      update((current) => pinRequestTab(current, id))
    },
    close(id: string) {
      const synced = syncFromStorage()
      const closed = closeRequestTab(state, id)
      const mutated = closed.state !== state
      if (mutated) {
        state = closed.state
        publish(sharedRequestTabsSnapshot(state), null)
      }
      if (synced.changed || mutated) emit()
      if (synced.closedActive && !closed.closedActive) {
        emitActiveClosed(state.tabs.find((tab) => tab.id === state.activeId) ?? null)
      }
      return closed
    },
    refresh(
      metadata: readonly RequestTabMetadata[],
      options?: { fillMissingOnly?: boolean; rememberMissing?: boolean },
    ) {
      update((current) => refreshRequestTabs(current, metadata, options))
    },
    markUnavailable(id: string) {
      update((current) => markRequestTabUnavailable(current, id))
    },
    remove(ids: ReadonlySet<string>) {
      update((current) => removeRequestTabs(current, ids))
    },
    dispose() {
      environment.channel?.removeEventListener('message', onMessage)
      environment.channel?.close()
      environment.storageEvents?.removeEventListener('storage', onStorage)
      listeners.clear()
      activeClosedListeners.clear()
    },
  }
}

function parseMessage(value: unknown): SharedRequestTabsMessage | null {
  const snapshot = parseSharedRequestTabsSnapshot(value)
  if (!snapshot || typeof value !== 'object' || value === null) return null
  const arrivalId = 'arrivalId' in value && typeof value.arrivalId === 'string' ? value.arrivalId : null
  return { ...snapshot, arrivalId }
}

const stores = new Map<string, RequestTabStore>()

export function requestTabStore(scope: string) {
  let store = stores.get(scope)
  if (!store) {
    store = createRequestTabStore(scope, browserEnvironment())
    stores.set(scope, store)
  }
  return store
}

function browserEnvironment(): RequestTabEnvironment {
  let storage: Storage | null = null
  try {
    storage = window.localStorage
  } catch {}
  return {
    storage,
    channel: typeof BroadcastChannel === 'function' ? new BroadcastChannel(CHANNEL_NAME) : null,
    storageEvents: window,
  }
}

const launchedPaths = new Set<string>()
const launchListeners = new Set<() => void>()
let launches = 0
let documentArrivalPending = true

export function queueRequestTabLaunch(pathname: string) {
  launchedPaths.add(pathname)
  launches += 1
  for (const listener of launchListeners) listener()
}

export function useRequestTabLaunches() {
  return useSyncExternalStore(subscribeLaunches, currentLaunches, noLaunches)
}

function subscribeLaunches(listener: () => void) {
  launchListeners.add(listener)
  return () => {
    launchListeners.delete(listener)
  }
}

function currentLaunches() {
  return launches
}

function noLaunches() {
  return 0
}

export function takeRequestTabVisit(pathname: string): RequestTabVisit {
  const documentArrival = documentArrivalPending && documentPathname() === pathname
  const launched = launchedPaths.delete(pathname)
  documentArrivalPending = false
  return documentArrival || launched ? 'arrival' : 'preview'
}

function documentPathname() {
  const [entry] = performance.getEntriesByType('navigation')
  return entry ? new URL(entry.name, window.location.origin).pathname : null
}

const unsubscribed = () => () => {}
const emptySnapshot = () => emptyRequestTabs

export function useRequestTabStore(scope: string | null) {
  return scope && typeof window !== 'undefined' ? requestTabStore(scope) : null
}

export function useRequestTabs(scope: string | null) {
  const store = useRequestTabStore(scope)
  return useSyncExternalStore(
    store?.subscribe ?? unsubscribed,
    store?.getSnapshot ?? emptySnapshot,
    emptySnapshot,
  )
}

export function useRequestTabDetail(
  scope: string,
  requestId: string,
  request: RequestSummaryResponse | null,
  unavailable: boolean,
) {
  const store = useRequestTabStore(scope)
  useEffect(() => {
    if (!store) return
    if (unavailable) store.markUnavailable(requestId)
    else if (request) store.refresh([requestTabMetadata(request)], { rememberMissing: true })
  }, [request, requestId, store, unavailable])
}
