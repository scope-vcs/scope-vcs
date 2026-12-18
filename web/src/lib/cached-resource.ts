import { createBoundedCache, type BoundedCacheOptions } from './bounded-cache'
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

export type CachedResourceOptions<T extends object> = BoundedCacheOptions<T> & {
  retainAcrossViewers?: boolean
  coalesceInvalidations?: boolean
  dropsValueOn?: (error: unknown) => boolean
}

export function createCachedResource<T extends object>({ retainAcrossViewers = false, coalesceInvalidations = false, dropsValueOn = () => false, ...options }: CachedResourceOptions<T>) {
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
    for (const subscribers of listeners.values()) {
      for (const listener of subscribers) listener()
    }
  }
  if (!retainAcrossViewers) onViewerChange(clear)

  return {
    ensure,
    async load(identity: string, version: string, load: (signal: AbortSignal) => Promise<T>): Promise<T> {
      if (getSnapshot(identity).error !== null) invalidate(identity)
      const attempt = request(identity, version, load)
      if (!attempt) return getSnapshot(identity).value as T
      const value = await attempt.promise
      if (value !== null) return value
      if (attempt.failed) await attempt.settled
      throw new Error('Resource is no longer available.')
    },
    getSnapshot,
    isCurrent(identity: string, version = '') {
      const snapshot = getSnapshot(identity)
      return attempts.get(identity)?.version === version || (!snapshot.stale && snapshot.error === null && snapshot.version === version)
    },
    getServerSnapshot: (): ResourceSnapshot<T> => emptySnapshot,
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
        }
      }
    },
    clear,
    stats: () => entries.stats(),
  }
}
