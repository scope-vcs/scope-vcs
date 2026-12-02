import type { RequestSummaryResponse } from '@/api/types.generated'
import { useEffect, useSyncExternalStore } from 'react'
import {
  closeRequestTab,
  emptyRequestTabs,
  parseSharedRequestTabs,
  pinRequestTab,
  receiveRequestTabs,
  refreshRequestTabs,
  removeRequestTabs,
  requestTabMetadata,
  sharedRequestTabs,
  visitRequestTab,
  type RequestTabLocation,
  type RequestTabMetadata,
  type RequestTabsState,
  type RequestTabVisit,
  type SharedRequestTab,
} from './request-tab-model'

const CHANNEL_NAME = 'scope:request-tabs'
const STORAGE_PREFIX = 'scope:request-tabs:'

type SharedRequestTabs = { tabs: SharedRequestTab[]; arrivalId: string | null }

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
  let state = receiveRequestTabs(emptyRequestTabs, readStored()?.tabs ?? [], null)

  function readStored() {
    try {
      const value = environment.storage?.getItem(key)
      return value ? parseShared(JSON.parse(value)) : null
    } catch {
      return null
    }
  }

  function publish(shared: SharedRequestTabs) {
    try {
      environment.storage?.setItem(key, JSON.stringify(shared))
    } catch {}
    environment.channel?.postMessage({ scope, ...shared })
  }

  function update(next: RequestTabsState, arrivalId: string | null = null) {
    if (next === state) return
    const before = JSON.stringify(sharedRequestTabs(state))
    state = next
    const tabs = sharedRequestTabs(next)
    if (arrivalId !== null || JSON.stringify(tabs) !== before) publish({ tabs, arrivalId })
    for (const listener of listeners) listener()
  }

  function receive(shared: SharedRequestTabs | null) {
    if (!shared) return
    const next = receiveRequestTabs(state, shared.tabs, shared.arrivalId)
    if (next === state) return
    state = next
    for (const listener of listeners) listener()
  }

  function onMessage(event: MessageEvent) {
    const data: unknown = event.data
    if (typeof data === 'object' && data !== null && 'scope' in data && data.scope === scope) {
      receive(parseShared(data))
    }
  }

  function onStorage(event: StorageEvent) {
    if (event.key !== key || !event.newValue) return
    try {
      receive(parseShared(JSON.parse(event.newValue)))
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
    visit(id: string | null, location: RequestTabLocation, visit: RequestTabVisit) {
      update(visitRequestTab(state, id, location, visit), visit === 'arrival' ? id : null)
    },
    pin(id: string) {
      update(pinRequestTab(state, id))
    },
    close(id: string) {
      const closed = closeRequestTab(state, id)
      update(closed.state)
      return closed
    },
    refresh(metadata: readonly RequestTabMetadata[]) {
      update(refreshRequestTabs(state, metadata))
    },
    remove(ids: ReadonlySet<string>) {
      update(removeRequestTabs(state, ids))
    },
    dispose() {
      environment.channel?.removeEventListener('message', onMessage)
      environment.channel?.close()
      environment.storageEvents?.removeEventListener('storage', onStorage)
      listeners.clear()
    },
  }
}

function parseShared(value: unknown): SharedRequestTabs | null {
  if (typeof value !== 'object' || value === null || !('tabs' in value)) return null
  const arrivalId = 'arrivalId' in value && typeof value.arrivalId === 'string' ? value.arrivalId : null
  return { tabs: parseSharedRequestTabs(value.tabs), arrivalId }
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
    if (unavailable) store.remove(new Set([requestId]))
    else if (request) store.refresh([requestTabMetadata(request)])
  }, [request, requestId, store, unavailable])
}
