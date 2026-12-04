import fc from 'fast-check'

export type Id = 'x' | 'y' | 'z'
export type Version = '1' | '2'
export type ListenerKind = 'counter' | 'joiner' | 'invalidator' | 'clearer'
export type SettleOutcome = 'resolve' | 'transient' | 'fatal'
export type Selection = Record<Id, boolean>
export type ResourceAction = { flush: boolean } & (
  | { kind: 'subscribe'; id: Id; listener: ListenerKind }
  | { kind: 'unsubscribe'; id: Id }
  | { kind: 'ensure' | 'load'; id: Id; version: Version }
  | { kind: 'settle'; pick: number; outcome: SettleOutcome; weight: number }
  | { kind: 'write' | 'seed'; id: Id; version: Version; weight: number }
  | { kind: 'writeIfUnchanged'; id: Id; version: Version; weight: number; current: boolean }
  | { kind: 'invalidate'; id: Id }
  | { kind: 'invalidateMatching' | 'removeMatching'; ids: Selection }
  | { kind: 'clear' | 'viewerChange' }
)
export type ResourceOptions = {
  maxEntries: number
  maxWeight: number | null
  weighted: boolean
  coalesce: boolean | null
  retainAcrossViewers: boolean | null
  dropsFatal: boolean
}
export type ResourceHistory = { options: ResourceOptions; actions: ReadonlyArray<ResourceAction> }

export type SnapshotView = { value: string | null; error: string | null; version: string | null; stale: boolean; pending: boolean }
export type InvocationView = { id: Id; version: string; aborted: boolean }
export type StepView = {
  result: unknown
  snapshots: Record<Id, SnapshotView>
  peeks: Record<Id, string | null>
  current: Record<Id, [boolean, boolean]>
  stats: { entries: number; totalWeight: number }
  notifications: Array<number>
  invocations: Array<InvocationView>
}
export type CallKind = 'ensure' | 'load' | 'join'
export type OutcomeView = { kind: CallKind; id: Id; outcome: string | null }
export type FinalView = { outcomes: Array<OutcomeView>; weighed: Record<string, number>; server: { stable: boolean; snapshot: SnapshotView } }
export type ResourceExpected = { steps: Array<StepView>; final: FinalView; reached: Array<string> }

export const ids: ReadonlyArray<Id> = ['x', 'y', 'z']
export const versions: ReadonlyArray<Version> = ['1', '2']
export const unavailable = 'Resource is no longer available.'
export const valueLabel = (step: number) => `v${step}`
export const drainLabel = (round: number) => `d${round}`
export const failureMessage = (outcome: SettleOutcome, step: number) => `${outcome} ${step}`
export const emptyView: SnapshotView = { value: null, error: null, version: null, stale: true, pending: false }

const idArbitrary = fc.constantFrom(...ids)
const versionArbitrary = fc.constantFrom(...versions)
const weightArbitrary = fc.integer({ min: 0, max: 4 })
const flushArbitrary = fc.oneof({ weight: 4, arbitrary: fc.constant(true) }, { weight: 1, arbitrary: fc.constant(false) })
const selectionArbitrary: fc.Arbitrary<Selection> = fc.record({ x: fc.boolean(), y: fc.boolean(), z: fc.boolean() })
export const actionArbitrary: fc.Arbitrary<ResourceAction> = fc.oneof(
  { weight: 2, arbitrary: fc.record({ flush: flushArbitrary, kind: fc.constant('subscribe' as const), id: idArbitrary, listener: fc.constantFrom<ListenerKind>('counter', 'joiner', 'invalidator', 'clearer') }) },
  { weight: 1, arbitrary: fc.record({ flush: flushArbitrary, kind: fc.constant('unsubscribe' as const), id: idArbitrary }) },
  { weight: 5, arbitrary: fc.record({ flush: flushArbitrary, kind: fc.constantFrom('ensure' as const, 'load' as const), id: idArbitrary, version: versionArbitrary }) },
  { weight: 5, arbitrary: fc.record({ flush: flushArbitrary, kind: fc.constant('settle' as const), pick: fc.integer({ min: 0, max: 3 }), outcome: fc.constantFrom<SettleOutcome>('resolve', 'resolve', 'transient', 'fatal'), weight: weightArbitrary }) },
  { weight: 2, arbitrary: fc.record({ flush: flushArbitrary, kind: fc.constantFrom('write' as const, 'seed' as const), id: idArbitrary, version: versionArbitrary, weight: weightArbitrary }) },
  { weight: 1, arbitrary: fc.record({ flush: flushArbitrary, kind: fc.constant('writeIfUnchanged' as const), id: idArbitrary, version: versionArbitrary, weight: weightArbitrary, current: fc.boolean() }) },
  { weight: 2, arbitrary: fc.record({ flush: flushArbitrary, kind: fc.constant('invalidate' as const), id: idArbitrary }) },
  { weight: 1, arbitrary: fc.record({ flush: flushArbitrary, kind: fc.constantFrom('invalidateMatching' as const, 'removeMatching' as const), ids: selectionArbitrary }) },
  { weight: 1, arbitrary: fc.record({ flush: flushArbitrary, kind: fc.constantFrom('clear' as const, 'viewerChange' as const) }) },
)
export const historyArbitrary: fc.Arbitrary<ResourceHistory> = fc.record({
  options: fc.record({
    maxEntries: fc.integer({ min: 0, max: 3 }),
    maxWeight: fc.constantFrom(null, 0, 2, 3, 5),
    weighted: fc.boolean(),
    coalesce: fc.constantFrom(null, false, true),
    retainAcrossViewers: fc.constantFrom(null, false, true),
    dropsFatal: fc.boolean(),
  }),
  actions: fc.array(actionArbitrary, { maxLength: 20 }),
})

type Attempt = { id: Id; version: string; stale: boolean; status: 'active' | 'cancelled' | 'resolved' | 'rejected'; value: string | null; error: string | null }
type Call = { kind: CallKind; id: Id; attempt: Attempt | null; cached: string | null }
type Handle = { id: Id; kind: ListenerKind; count: number; active: boolean }
type Invocation = { attempt: Attempt; settled: boolean }
type Settlement = { attempt: Attempt; outcome: SettleOutcome; text: string }
type Placed = { id: Id; snap: SnapshotView }

export function resourceModel(history: ResourceHistory): ResourceExpected {
  const options = history.options
  const maxWeight = options.maxWeight ?? Number.POSITIVE_INFINITY
  const weights = new Map<string, number>()
  const weighed = new Set<string>()
  const reached = new Set<string>()
  const handles: Array<Handle> = []
  const calls: Array<Call> = []
  const invocations: Array<Invocation> = []
  const awaitingInvocation: Array<Attempt> = []
  const settlements: Array<Settlement> = []
  let retained: Array<Placed> = []
  let visible: Array<Placed> = []
  let attempts: Array<Attempt> = []
  let starting: Attempt | null = null

  const active = (id: Id) => attempts.find((attempt) => attempt.id === id)
  const mounted = (id: Id) => handles.some((handle) => handle.active && handle.id === id)
  const inFlight = (attempt: Attempt): SnapshotView => ({ value: null, error: null, version: attempt.version, stale: attempt.stale, pending: true })
  const snapshotOf = (id: Id): SnapshotView => {
    const shown = visible.find((entry) => entry.id === id) ?? retained.find((entry) => entry.id === id)
    if (shown) return shown.snap
    const attempt = active(id)
    return attempt ? inFlight(attempt) : emptyView
  }
  const weightOf = (label: string | null) => label === null || !options.weighted ? 0 : weights.get(label) ?? 0
  const totalWeight = () => retained.reduce((total, entry) => total + weightOf(entry.snap.value), 0)
  const setVisible = (id: Id, snap: SnapshotView) => {
    const index = visible.findIndex((entry) => entry.id === id)
    visible = index === -1 ? [...visible, { id, snap }] : visible.map((entry) => entry.id === id ? { id, snap } : entry)
  }
  const record = (kind: CallKind, id: Id, attempt: Attempt | null, cached: string | null) => {
    calls.push({ kind, id, attempt, cached })
  }

  function publish(id: Id, snap: SnapshotView) {
    if (snap.value !== null && options.weighted) weighed.add(snap.value)
    const weight = weightOf(snap.value)
    retained = retained.filter((entry) => entry.id !== id)
    if (options.maxEntries > 0 && weight <= maxWeight) {
      retained.push({ id, snap })
      while (retained.length > options.maxEntries || totalWeight() > maxWeight) {
        reached.add('retained eviction')
        retained.shift()
      }
    }
    if (mounted(id)) setVisible(id, snap)
    notify(id)
  }

  function notify(id: Id) {
    for (const handle of handles.filter((candidate) => candidate.active && candidate.id === id)) {
      handle.count += 1
      const snap = snapshotOf(id)
      if (handle.kind === 'joiner' && snap.pending && snap.version !== null) ensure('join', id, snap.version)
      if (handle.kind === 'invalidator' && snap.error !== null) invalidate(id)
      if (handle.kind === 'clearer' && snap.error !== null) clear()
    }
  }

  function cancel(id: Id) {
    const attempt = active(id)
    if (!attempt) return
    attempt.status = 'cancelled'
    attempts = attempts.filter((candidate) => candidate !== attempt)
  }

  function ensure(kind: CallKind, id: Id, version: string) {
    const existing = active(id)
    if (existing?.version === version) {
      if (starting === existing) reached.add('join during start notification')
      record(kind, id, existing, null)
      return
    }
    const touched = retained.find((entry) => entry.id === id)
    if (touched) retained = [...retained.filter((entry) => entry !== touched), touched]
    const snap = snapshotOf(id)
    if (!snap.stale && snap.version === version) {
      if (snap.error !== null) reached.add('error not retried')
      record(kind, id, null, snap.value)
      return
    }
    cancel(id)
    const attempt: Attempt = { id, version, stale: false, status: 'active', value: null, error: null }
    attempts.push(attempt)
    awaitingInvocation.push(attempt)
    const outer = starting
    starting = attempt
    publish(id, { ...snap, error: null, version, stale: false, pending: true })
    starting = outer
    record(kind, id, attempt, null)
  }

  function invalidate(id: Id) {
    const current = snapshotOf(id)
    const attempt = active(id)
    if (options.coalesce === true && attempt) {
      reached.add('coalesced invalidation in flight')
      attempt.stale = true
      publish(id, { ...current, error: null, stale: true })
      return
    }
    cancel(id)
    if (current !== emptyView) publish(id, { ...current, error: null, stale: true, pending: false })
  }

  function remove(id: Id) {
    cancel(id)
    retained = retained.filter((entry) => entry.id !== id)
    visible = visible.filter((entry) => entry.id !== id)
    notify(id)
  }

  function clear() {
    for (const attempt of attempts) cancel(attempt.id)
    retained = []
    visible = []
    for (const id of ids) notify(id)
  }

  const identities = () => [...new Set([...retained.map((entry) => entry.id), ...attempts.map((attempt) => attempt.id), ...visible.map((entry) => entry.id)])]

  function settleAttempt({ attempt, outcome, text }: Settlement) {
    if (attempt.status !== 'active') {
      reached.add('late settlement ignored')
      return
    }
    attempts = attempts.filter((candidate) => candidate !== attempt)
    if (outcome === 'resolve') {
      attempt.status = 'resolved'
      attempt.value = text
      if (attempt.stale) reached.add('coalesced settle stale')
      publish(attempt.id, { value: text, error: null, version: attempt.version, stale: attempt.stale, pending: false })
      return
    }
    attempt.status = 'rejected'
    attempt.error = text
    const snap = snapshotOf(attempt.id)
    if (snap === emptyView) reached.add('evicted in-flight error')
    const dropped = options.dropsFatal && outcome === 'fatal'
    reached.add(dropped ? 'error dropped value' : snap.value === null ? 'error without value' : 'error kept value')
    if (handles.some((handle) => handle.active && handle.id === attempt.id && (handle.kind === 'invalidator' || handle.kind === 'clearer'))) {
      reached.add('error with reacting subscriber')
    }
    publish(attempt.id, { ...snap, value: dropped ? null : snap.value, error: text, version: attempt.version, stale: attempt.stale, pending: false })
    if (calls.some((call) => call.kind === 'load' && call.attempt === attempt) && snapshotOf(attempt.id).error === null) reached.add('load error after reentrant reaction')
  }

  function flush() {
    for (const attempt of awaitingInvocation.splice(0)) {
      if (attempt.status === 'active') invocations.push({ attempt, settled: false })
      else reached.add('load skipped after abort')
    }
    for (const settlement of settlements.splice(0)) settleAttempt(settlement)
  }

  function settle(pick: number, outcome: SettleOutcome, text: string, weight: number) {
    const outstanding = invocations.filter((invocation) => !invocation.settled)
    const chosen = outstanding[pick % Math.max(outstanding.length, 1)]
    if (!chosen) return
    chosen.settled = true
    if (outcome === 'resolve') weights.set(text, weight)
    settlements.push({ attempt: chosen.attempt, outcome, text })
  }

  function apply(action: ResourceAction, step: number): unknown {
    switch (action.kind) {
      case 'subscribe': {
        const snap = snapshotOf(action.id)
        handles.push({ id: action.id, kind: action.listener, count: 0, active: true })
        setVisible(action.id, snap)
        return undefined
      }
      case 'unsubscribe': {
        const handle = handles.find((candidate) => candidate.active && candidate.id === action.id)
        if (handle) handle.active = false
        if (!mounted(action.id)) visible = visible.filter((entry) => entry.id !== action.id)
        return undefined
      }
      case 'ensure':
        ensure('ensure', action.id, action.version)
        return undefined
      case 'load':
        if (snapshotOf(action.id).error !== null) invalidate(action.id)
        ensure('load', action.id, action.version)
        return undefined
      case 'settle':
        settle(action.pick, action.outcome, action.outcome === 'resolve' ? valueLabel(step) : failureMessage(action.outcome, step), action.weight)
        return undefined
      case 'write':
        weights.set(valueLabel(step), action.weight)
        cancel(action.id)
        publish(action.id, { value: valueLabel(step), error: null, version: action.version, stale: false, pending: false })
        return undefined
      case 'writeIfUnchanged':
        if (!action.current) {
          reached.add('writeIfUnchanged rejected')
          return false
        }
        weights.set(valueLabel(step), action.weight)
        cancel(action.id)
        publish(action.id, { value: valueLabel(step), error: null, version: action.version, stale: false, pending: false })
        return true
      case 'seed': {
        const snap = snapshotOf(action.id)
        if (snap.version !== null) {
          if (snap.pending && !mounted(action.id) && !retained.some((entry) => entry.id === action.id)) reached.add('seed blocked by evicted in-flight')
          return undefined
        }
        weights.set(valueLabel(step), action.weight)
        publish(action.id, { value: valueLabel(step), error: null, version: action.version, stale: false, pending: false })
        return undefined
      }
      case 'invalidate':
        invalidate(action.id)
        return undefined
      case 'invalidateMatching':
        for (const id of identities()) if (action.ids[id]) invalidate(id)
        return undefined
      case 'removeMatching':
        for (const id of identities()) if (action.ids[id]) remove(id)
        return undefined
      case 'clear':
        clear()
        return undefined
      case 'viewerChange':
        if (options.retainAcrossViewers !== true) {
          reached.add('viewer change cleared')
          clear()
        }
        return undefined
    }
  }

  const isCurrent = (id: Id, version: string) => {
    const snap = snapshotOf(id)
    if (snap.error !== null && snap.version === version) reached.add('current false on error')
    return active(id)?.version === version || (!snap.stale && snap.error === null && snap.version === version)
  }
  const view = (result: unknown): StepView => {
    for (const id of ids) {
      const evicted = !mounted(id) && !retained.some((entry) => entry.id === id) && active(id) !== undefined
      if (evicted) reached.add('evicted in-flight pending')
      const shown = visible.find((entry) => entry.id === id)
      if (shown && shown.snap.value !== null && !retained.some((entry) => entry.id === id)) reached.add('mounted beyond budget')
    }
    return {
      result,
      snapshots: { x: { ...snapshotOf('x') }, y: { ...snapshotOf('y') }, z: { ...snapshotOf('z') } },
      peeks: { x: snapshotOf('x').value, y: snapshotOf('y').value, z: snapshotOf('z').value },
      current: { x: [isCurrent('x', '1'), isCurrent('x', '2')], y: [isCurrent('y', '1'), isCurrent('y', '2')], z: [isCurrent('z', '1'), isCurrent('z', '2')] },
      stats: { entries: retained.length, totalWeight: totalWeight() },
      notifications: handles.map((handle) => handle.count),
      invocations: invocations.map(({ attempt }) => ({ id: attempt.id, version: attempt.version, aborted: attempt.status === 'cancelled' })),
    }
  }

  const steps = history.actions.map((action, step) => {
    const result = apply(action, step)
    if (action.flush) flush()
    return view(result)
  })
  flush()
  for (let round = 0; invocations.some((invocation) => !invocation.settled); round += 1) {
    settle(0, 'resolve', drainLabel(round), 1)
    flush()
  }
  const outcomeOf = (call: Call): string | null => {
    const attempt = call.attempt
    if (!attempt) return call.cached === null ? call.kind === 'load' ? `error:${unavailable}` : null : `value:${call.cached}`
    if (attempt.status === 'resolved') return `value:${attempt.value ?? ''}`
    if (call.kind !== 'load') return null
    if (attempt.status === 'rejected') return `error:${attempt.error ?? ''}`
    reached.add('load cancelled')
    return `error:${unavailable}`
  }
  const outcomes = calls.map((call) => ({ kind: call.kind, id: call.id, outcome: outcomeOf(call) }))
  return {
    steps,
    final: { outcomes, weighed: Object.fromEntries([...weighed].map((label) => [label, 1])), server: { stable: true, snapshot: emptyView } },
    reached: [...reached],
  }
}
