import { createBoundedCache, type BoundedCacheOptions } from './bounded-cache'
import { endPageLoads } from './page-loads'
import { onServer, perPage } from './page-state'
import { onViewerChange } from './viewer-state'

type ResourceSnapshot<T> = {
  value: T | null
  error: unknown
  version: string | null
  stale: boolean
  pending: boolean
}

type ResourceAttempt<T> = {
  controller: AbortController
  promise: Promise<T | null>
  settled: Promise<T>
  version: string
  snapshot: ResourceSnapshot<T>
  failed: boolean
}

const emptySnapshot: ResourceSnapshot<never> = {
  value: null, error: null, version: null, stale: true, pending: false,
}
const inFlightSnapshot = (version: string, stale: boolean): ResourceSnapshot<never> => ({
  value: null, error: null, version, stale, pending: true,
})

export type CachedResourceStore<T extends object> = ReturnType<typeof createCachedResource<T>>

type StoreOptions<T extends object> = BoundedCacheOptions<T> & {
  coalesceInvalidations?: boolean
  stopsUnwatched?: boolean
  dropsValueOn?: (error: unknown) => boolean
  onHandedOver?: (value: T) => void
}

export type CachedResourceOptions<T extends object> = StoreOptions<T> & {
  name: string
  retainAcrossViewers?: boolean
}

const IDENTITY_SEPARATOR_REPLACED_BY_HTML = '\0'

type HandedOverEntry<T extends object = object> = { identity: string[]; value: T; version: string }
export type HandedOverResources = Record<string, HandedOverEntry[]>

type PageStore = {
  failed: () => boolean
  handOver: () => HandedOverEntry[]
  receive: (entries: HandedOverEntry[]) => void
}

const pageResources = perPage(() => ({
  stores: new Map<string, PageStore>(),
  waiting: new Map<string, HandedOverEntry[]>(),
  handedOver: false,
}))

onViewerChange(() => pageResources().waiting.clear())

export function handOverPageResources(): HandedOverResources {
  const page = pageResources()
  page.handedOver = true
  endPageLoads()
  return Object.fromEntries([...page.stores]
    .map(([name, store]) => [name, store.handOver()] as const)
    .filter(([, entries]) => entries.length > 0))
}

export function pageResourceFailed() {
  return [...pageResources().stores.values()].some((store) => store.failed())
}

export function receivePageResources(resources: HandedOverResources) {
  const { stores, waiting } = pageResources()
  for (const [name, entries] of Object.entries(resources)) {
    const store = stores.get(name)
    if (store) store.receive(entries)
    else waiting.set(name, entries)
  }
}

function joinPage(name: string, store: PageStore) {
  const { stores, waiting } = pageResources()
  if (onServer && stores.has(name)) throw new Error(`Two cached resources are named ${name}, so the browser could mix up their values.`)
  stores.set(name, store)
  store.receive(waiting.get(name) ?? [])
  waiting.delete(name)
}

export function createCachedResource<T extends object>({ name, retainAcrossViewers = false, ...options }: CachedResourceOptions<T>) {
  const store = perPage(() => {
    const created = createStore<T>(options)
    joinPage(name, created)
    return created
  })
  const resource: Omit<ReturnType<typeof createStore<T>>, keyof PageStore> = {
    ensure: (...input) => store().ensure(...input),
    load: (...input) => store().load(...input),
    getSnapshot: (...input) => store().getSnapshot(...input),
    getServerSnapshot: (...input) => store().getServerSnapshot(...input),
    isCurrent: (...input) => store().isCurrent(...input),
    identities: () => store().identities(),
    remove: (...input) => store().remove(...input),
    removeMatching: (...input) => store().removeMatching(...input),
    invalidate: (...input) => store().invalidate(...input),
    invalidateMatching: (...input) => store().invalidateMatching(...input),
    peek: (...input) => store().peek(...input),
    seed: (...input) => store().seed(...input),
    write: (...input) => store().write(...input),
    writeIfUnchanged: (...input) => store().writeIfUnchanged(...input),
    subscribe: (...input) => store().subscribe(...input),
    clear: () => store().clear(),
    stats: () => store().stats(),
  }
  if (!retainAcrossViewers) onViewerChange(resource.clear)
  return resource
}

function createStore<T extends object>({ coalesceInvalidations = false, stopsUnwatched = false, dropsValueOn = () => false, onHandedOver, ...options }: StoreOptions<T>) {
  const weights = new WeakMap<T, number>()
  const weightOfValue = (value: T) => {
    const known = weights.get(value)
    if (known !== undefined) return known
    const weight = options.weightOf?.(value) ?? 0
    weights.set(value, weight)
    return weight
  }
  const entries = createBoundedCache<string, ResourceSnapshot<T>>({
    ...options,
    weightOf: (snapshot) => snapshot.value === null ? 0 : weightOfValue(snapshot.value),
  })
  const attempts = new Map<string, ResourceAttempt<T>>()
  const listeners = new Map<string, Set<() => void>>()
  const visible = new Map<string, ResourceSnapshot<T>>()
  const received = new Map<string, ResourceSnapshot<T>>()
  let handoff: { identity: string; snapshot: ResourceSnapshot<T> } | null = null

  const getSnapshot = (identity: string): ResourceSnapshot<T> => visible.get(identity) ?? entries.peek(identity)
    ?? (handoff?.identity === identity ? handoff.snapshot : undefined) ?? attempts.get(identity)?.snapshot ?? emptySnapshot
  const publish = (identity: string, snapshot: ResourceSnapshot<T>) => {
    entries.set(identity, snapshot)
    if (handoff?.identity === identity) handoff = null
    if (listeners.has(identity)) visible.set(identity, snapshot)
    else if (snapshot.value !== null && entries.peek(identity) !== snapshot) handoff = { identity, snapshot }
    for (const listener of listeners.get(identity) ?? []) listener()
  }
  const cancel = (identity: string) => {
    attempts.get(identity)?.controller.abort()
    attempts.delete(identity)
  }
  const remove = (identity: string) => {
    cancel(identity)
    if (handoff?.identity === identity) handoff = null
    entries.delete(identity)
    visible.delete(identity)
    received.delete(identity)
    for (const listener of listeners.get(identity) ?? []) listener()
  }
  const identities = () => new Set([...entries.keys(), ...attempts.keys(), ...visible.keys(), ...handoff ? [handoff.identity] : []])

  function invalidate(identity: string, coalesce = coalesceInvalidations) {
    const current = getSnapshot(identity)
    const attempt = attempts.get(identity)
    if (coalesce && attempt) {
      attempt.snapshot = inFlightSnapshot(attempt.version, true)
      publish(identity, { ...current, error: null, stale: true })
      return
    }
    cancel(identity)
    if (current !== emptySnapshot) publish(identity, { ...current, error: null, stale: true, pending: false })
  }

  function request(identity: string, version: string, load: (signal: AbortSignal) => Promise<T>) {
    const existing = attempts.get(identity)
    if (existing?.version === version) return existing
    entries.get(identity)
    const snapshot = getSnapshot(identity)
    if (!snapshot.stale && snapshot.version === version) return null
    if (pageResources().handedOver) return null
    cancel(identity)
    const controller = new AbortController()
    const settled = Promise.resolve().then(() => {
      controller.signal.throwIfAborted()
      return load(controller.signal)
    })
    const attempt: ResourceAttempt<T> = {
      controller,
      settled,
      version,
      snapshot: inFlightSnapshot(version, false),
      failed: false,
      promise: settled.then(
        (value) => {
          if (attempts.get(identity) !== attempt) return null
          attempts.delete(identity)
          publish(identity, { value, error: null, version, stale: attempt.snapshot.stale, pending: false })
          return value
        },
        (error: unknown) => {
          if (attempts.get(identity) !== attempt) return null
          attempts.delete(identity)
          attempt.failed = true
          const snapshot = getSnapshot(identity)
          const value = dropsValueOn(error) ? null : snapshot.value
          publish(identity, { ...snapshot, value, error: error ?? {}, version, stale: attempt.snapshot.stale, pending: false })
          return null
        },
      ),
    }
    attempts.set(identity, attempt)
    publish(identity, { ...snapshot, error: null, version, stale: false, pending: true })
    return attempt
  }

  function ensure(identity: string, version: string, load: (signal: AbortSignal) => Promise<T>) {
    return request(identity, version, load)?.promise ?? Promise.resolve(getSnapshot(identity).value)
  }

  function clear() {
    for (const identity of attempts.keys()) cancel(identity)
    handoff = null
    entries.clear()
    visible.clear()
    received.clear()
    for (const subscribers of listeners.values()) {
      for (const listener of subscribers) listener()
    }
  }

  return {
    ensure,
    async load(identity: string, version: string, load: (signal: AbortSignal) => Promise<T>): Promise<T> {
      if (getSnapshot(identity).error !== null) invalidate(identity)
      const attempt = request(identity, version, load)
      const value = attempt ? await attempt.promise : getSnapshot(identity).value
      if (value !== null) return value
      if (attempt?.failed) await attempt.settled
      throw new Error('Resource is no longer available.')
    },
    getSnapshot,
    isCurrent(identity: string, version = '') {
      const snapshot = getSnapshot(identity)
      return attempts.get(identity)?.version === version || (!snapshot.stale && snapshot.error === null && snapshot.version === version)
    },
    getServerSnapshot(identity: string | null): ResourceSnapshot<T> {
      if (identity === null) return emptySnapshot
      return onServer ? getSnapshot(identity) : received.get(identity) ?? emptySnapshot
    },
    identities,
    remove,
    invalidate,
    invalidateMatching(matches: (identity: string) => boolean) {
      for (const identity of identities()) if (matches(identity)) invalidate(identity)
    },
    removeMatching(matches: (identity: string) => boolean) {
      for (const identity of identities()) if (matches(identity)) remove(identity)
    },
    peek: (identity: string) => getSnapshot(identity).value,
    seed(identity: string, value: T, version = '') {
      if (getSnapshot(identity).version !== null) return
      publish(identity, { value, version, error: null, stale: false, pending: false })
    },
    write(identity: string, value: T, version = '') {
      cancel(identity)
      publish(identity, { value, version, error: null, stale: false, pending: false })
    },
    writeIfUnchanged(identity: string, snapshot: ResourceSnapshot<T>, value: T, version = '') {
      if (getSnapshot(identity) !== snapshot) return false
      this.write(identity, value, version)
      return true
    },
    subscribe(identity: string, listener: () => void) {
      let subscribers = listeners.get(identity)
      if (!subscribers) listeners.set(identity, subscribers = new Set())
      subscribers.add(listener)
      visible.set(identity, getSnapshot(identity))
      if (handoff?.identity === identity) handoff = null
      return () => {
        subscribers.delete(listener)
        if (subscribers.size === 0) {
          listeners.delete(identity)
          visible.delete(identity)
          if (stopsUnwatched) queueMicrotask(() => {
            if (!listeners.has(identity) && attempts.has(identity)) remove(identity)
          })
        }
      }
    },
    clear,
    stats: () => entries.stats(),
    failed: () => [...identities()].some((identity) => getSnapshot(identity).error !== null),
    handOver() {
      const loaded: Array<HandedOverEntry<T>> = []
      for (const identity of identities()) {
        cancel(identity)
        const { value, version, error, pending, stale } = getSnapshot(identity)
        if (value === null || version === null || error !== null || pending || stale) remove(identity)
        else loaded.push({ identity: identity.split(IDENTITY_SEPARATOR_REPLACED_BY_HTML), value, version })
      }
      return loaded
    },
    receive(loaded: HandedOverEntry[]) {
      for (const { version, ...entry } of loaded) {
        const identity = entry.identity.join(IDENTITY_SEPARATOR_REPLACED_BY_HTML)
        const value = entry.value as T
        const snapshot = { value, version, error: null, stale: false, pending: false }
        received.set(identity, snapshot)
        if (getSnapshot(identity).version === null) publish(identity, snapshot)
        onHandedOver?.(value)
      }
    },
  }
}
