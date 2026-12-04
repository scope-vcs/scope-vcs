import { vi } from 'vitest'
import { differs, oracleProperty, pass, type Observation, type Verdict } from '@tanstack/oracles'
import { createCachedResource } from './cached-resource'
import {
  drainLabel, failureMessage, historyArbitrary, ids, resourceModel, unavailable, valueLabel,
  type CallKind, type FinalView, type Id, type ListenerKind, type OutcomeView, type ResourceAction,
  type ResourceExpected, type ResourceHistory, type SettleOutcome, type SnapshotView, type StepView,
} from './cached-resource-oracle-model'
import { resetViewerState } from './viewer-state'

const viewerResets = vi.hoisted(() => new Set<() => void>())

vi.mock('./viewer-state', () => ({
  onViewerChange: (reset: () => void) => {
    viewerResets.add(reset)
  },
  resetViewerState: () => {
    for (const reset of viewerResets) reset()
  },
}))

type Value = { label: string; weight: number }
type Deferred = { resolve: (value: Value) => void; reject: (error: Error) => void }
type Invocation = { id: Id; version: string; signal: AbortSignal; deferred: Deferred; settled: boolean }
type Handle = { id: Id; count: number; leave: () => void; active: boolean }

const lawAuthority = 'Decision by Adam Blumoff (GitHub adamblumoff), 2026-12-03: approved cached-resource laws L1-L7 with decisions 2b and 2c'
const flush = () => new Promise<void>((resolve) => { setImmediate(resolve) })
const errorText = (error: unknown) => error instanceof Error ? error.message : String(error)
const capture = (read: () => unknown) => {
  try {
    return read()
  } catch (error) {
    return { threw: errorText(error) }
  }
}
const thrown = (value: unknown): value is { threw: string } => typeof value === 'object' && value !== null && 'threw' in value

function snapshotView(
  snapshot: { value: Value | null; error: unknown; version: string | null; stale: boolean; pending: boolean },
  rejectedErrors?: ReadonlyMap<unknown, string>,
): SnapshotView {
  return {
    value: snapshot.value?.label ?? null,
    error: snapshot.error === null
      ? null
      : rejectedErrors
        ? rejectedErrors.get(snapshot.error) ?? `cloned-error:${errorText(snapshot.error)}`
        : errorText(snapshot.error),
    version: snapshot.version,
    stale: snapshot.stale,
    pending: snapshot.pending,
  }
}

async function driver(history: ResourceHistory, observe: (checkpoint: string, value: unknown) => void) {
  const { options } = history
  const beforeResets = new Set(viewerResets)
  const weighed = new Map<string, number>()
  let created: ReturnType<typeof createCachedResource<Value>> | undefined
  try {
    created = createCachedResource<Value>({
      maxEntries: options.maxEntries,
      ...(options.maxWeight === null ? {} : { maxWeight: options.maxWeight }),
      ...(options.weighted ? { weightOf: (value: Value) => { weighed.set(value.label, (weighed.get(value.label) ?? 0) + 1); return value.weight } } : {}),
      ...(options.coalesce === null ? {} : { coalesceInvalidations: options.coalesce }),
      ...(options.retainAcrossViewers === null ? {} : { retainAcrossViewers: options.retainAcrossViewers }),
      ...(options.dropsFatal ? { dropsValueOn: (error: unknown) => errorText(error).startsWith('fatal') } : {}),
    })
  } catch (error) {
    for (const reset of viewerResets) if (!beforeResets.has(reset)) viewerResets.delete(reset)
    observe('final', { threw: errorText(error) })
    return
  }
  const store = created
  const server = capture(() => store.getServerSnapshot()) as ReturnType<typeof store.getServerSnapshot>
  const invocations: Array<Invocation> = []
  const rejectedErrors = new Map<unknown, string>()
  const outcomes: Array<OutcomeView> = []
  const handles: Array<Handle> = []

  const loader = (id: Id, version: string) => (signal: AbortSignal) => new Promise<Value>((resolve, reject) => {
    invocations.push({ id, version, signal, deferred: { resolve, reject }, settled: false })
  })
  const track = (kind: CallKind, id: Id, promise: Promise<Value | null>) => {
    const outcome: OutcomeView = { kind, id, outcome: 'unsettled' }
    outcomes.push(outcome)
    promise.then(
      (value) => { outcome.outcome = value === null ? null : `value:${value.label}` },
      (error: unknown) => {
        const original = rejectedErrors.get(error)
        outcome.outcome = original !== undefined
          ? `error:${original}`
          : error instanceof Error && error.message === unavailable
            ? `error:${unavailable}`
            : `cloned-error:${errorText(error)}`
      },
    ).catch(() => undefined)
  }
  const subscribe = (id: Id, kind: ListenerKind) => {
    const handle: Handle = { id, count: 0, leave: () => undefined, active: true }
    handles.push(handle)
    handle.leave = store.subscribe(id, () => {
      handle.count += 1
      const snapshot = store.getSnapshot(id)
      if (kind === 'joiner' && snapshot.pending && snapshot.version !== null) track('join', id, store.ensure(id, snapshot.version, loader(id, snapshot.version)))
      if (kind === 'invalidator' && snapshot.error !== null) store.invalidate(id)
      if (kind === 'clearer' && snapshot.error !== null) store.clear()
    })
  }
  const settle = (pick: number, outcome: SettleOutcome, text: string, weight: number) => {
    const outstanding = invocations.filter((invocation) => !invocation.settled)
    const chosen = outstanding[pick % Math.max(outstanding.length, 1)]
    if (!chosen) return
    chosen.settled = true
    if (outcome === 'resolve') chosen.deferred.resolve({ label: text, weight })
    else {
      const failure = new Error(text)
      rejectedErrors.set(failure, text)
      chosen.deferred.reject(failure)
    }
  }
  const apply = (action: ResourceAction, step: number): unknown => {
    switch (action.kind) {
      case 'subscribe': return subscribe(action.id, action.listener)
      case 'unsubscribe': {
        const handle = handles.find((candidate) => candidate.active && candidate.id === action.id)
        if (!handle) return undefined
        handle.active = false
        return handle.leave()
      }
      case 'ensure': return track('ensure', action.id, store.ensure(action.id, action.version, loader(action.id, action.version)))
      case 'load': return track('load', action.id, store.load(action.id, action.version, loader(action.id, action.version)))
      case 'settle': return settle(action.pick, action.outcome, action.outcome === 'resolve' ? valueLabel(step) : failureMessage(action.outcome, step), action.weight)
      case 'write': return store.write(action.id, { label: valueLabel(step), weight: action.weight }, action.version)
      case 'seed': return store.seed(action.id, { label: valueLabel(step), weight: action.weight }, action.version)
      case 'writeIfUnchanged': {
        const snapshot = store.getSnapshot(action.id)
        return store.writeIfUnchanged(action.id, action.current ? snapshot : { ...snapshot }, { label: valueLabel(step), weight: action.weight }, action.version)
      }
      case 'invalidate': return store.invalidate(action.id)
      case 'invalidateMatching': return store.invalidateMatching((id) => action.ids[id as Id])
      case 'removeMatching': return store.removeMatching((id) => action.ids[id as Id])
      case 'clear': return store.clear()
      case 'viewerChange': return resetViewerState()
    }
  }
  const view = (result: unknown): StepView => ({
    result,
    snapshots: {
      x: snapshotView(store.getSnapshot('x'), rejectedErrors),
      y: snapshotView(store.getSnapshot('y'), rejectedErrors),
      z: snapshotView(store.getSnapshot('z'), rejectedErrors),
    },
    peeks: { x: store.peek('x')?.label ?? null, y: store.peek('y')?.label ?? null, z: store.peek('z')?.label ?? null },
    current: {
      x: [store.isCurrent('x', '1'), store.isCurrent('x', '2')],
      y: [store.isCurrent('y', '1'), store.isCurrent('y', '2')],
      z: [store.isCurrent('z', '1'), store.isCurrent('z', '2')],
    },
    stats: store.stats(),
    notifications: handles.map((handle) => handle.count),
    invocations: invocations.map((invocation) => ({ id: invocation.id, version: invocation.version, aborted: invocation.signal.aborted })),
  })

  try {
    for (const [step, action] of history.actions.entries()) {
      let result: unknown
      try {
        result = apply(action, step)
      } catch (error) {
        result = { threw: errorText(error) }
      }
      if (action.flush) await flush()
      observe('step', capture(() => view(result)))
    }
    await flush()
    for (let round = 0; invocations.some((invocation) => !invocation.settled); round += 1) {
      settle(0, 'resolve', drainLabel(round), 1)
      await flush()
    }
    observe('final', capture((): FinalView => ({
      outcomes,
      weighed: Object.fromEntries(weighed),
      server: { stable: store.getServerSnapshot() === server, snapshot: snapshotView(server) },
    })))
  } finally {
    for (const handle of handles) if (handle.active) handle.leave()
    for (const reset of viewerResets) if (!beforeResets.has(reset)) viewerResets.delete(reset)
  }
}

type StepProjection = (step: StepView) => unknown
type FinalProjection = (final: FinalView) => unknown
const valuesAt = (trace: ReadonlyArray<Observation>, checkpoint: string) => trace.filter((observation) => observation.checkpoint === checkpoint).map((observation) => observation.value)

function judge(law: string, trace: ReadonlyArray<Observation>, expected: ResourceExpected, step: StepProjection | null, final: FinalProjection | null): Verdict {
  const observed = valuesAt(trace, 'step') as Array<StepView>
  const count = differs('step', law, observed.length, expected.steps.length, 'the number of observed steps differs from the plan')
  if (count) return count
  if (step) {
    for (const [index, owed] of expected.steps.entries()) {
      const seen = observed[index]
      if (!seen) continue
      const verdict = differs('step', law, { index, value: thrown(seen) ? seen : step(seen) }, { index, value: step(owed) })
      if (verdict) return verdict
    }
  }
  if (final) {
    const seen = valuesAt(trace, 'final')[0] as FinalView | undefined
    const verdict = differs('final', law, seen === undefined || thrown(seen) ? seen ?? null : final(seen), final(expected.final))
    if (verdict) return verdict
  }
  return pass
}

const each = <Field>(read: (snapshot: SnapshotView) => Field) => (step: StepView) => ids.map((id) => read(step.snapshots[id]))
const outcomesOf = (kinds: ReadonlyArray<CallKind>) => (final: FinalView) => final.outcomes.filter((outcome) => kinds.includes(outcome.kind))

const a = {
  subscribe: (id: Id, listener: ListenerKind): ResourceAction => ({ flush: true, kind: 'subscribe', id, listener }),
  unsubscribe: (id: Id): ResourceAction => ({ flush: true, kind: 'unsubscribe', id }),
  ensure: (id: Id, version: '1' | '2', flushAfter = true): ResourceAction => ({ flush: flushAfter, kind: 'ensure', id, version }),
  load: (id: Id, version: '1' | '2'): ResourceAction => ({ flush: true, kind: 'load', id, version }),
  settle: (pick: number, outcome: SettleOutcome, weight = 1): ResourceAction => ({ flush: true, kind: 'settle', pick, outcome, weight }),
  write: (id: Id, version: '1' | '2', weight = 1): ResourceAction => ({ flush: true, kind: 'write', id, version, weight }),
  seed: (id: Id, version: '1' | '2'): ResourceAction => ({ flush: true, kind: 'seed', id, version, weight: 1 }),
  invalidate: (id: Id): ResourceAction => ({ flush: true, kind: 'invalidate', id }),
  viewerChange: (): ResourceAction => ({ flush: true, kind: 'viewerChange' }),
  writeIfUnchanged: (id: Id, current: boolean): ResourceAction => ({ flush: true, kind: 'writeIfUnchanged', id, version: '1', weight: 1, current }),
}
const roomy = { maxEntries: 3, maxWeight: null, weighted: true, coalesce: false, retainAcrossViewers: true, dropsFatal: false }
const build = (name: string, enters: ReadonlyArray<string>, options: Partial<ResourceHistory['options']>, actions: ReadonlyArray<ResourceAction>) => ({
  name,
  enters,
  build: (base: ResourceHistory): ResourceHistory => ({ options: { ...base.options, ...roomy, ...options }, actions: [...actions, ...base.actions.slice(0, 20 - actions.length)] }),
})
const constructed = [
  build('subscriber joins during the start notification', ['join during start notification'], {}, [a.subscribe('x', 'joiner'), a.ensure('x', '1'), a.settle(0, 'resolve')]),
  build('refresh error keeps or drops the value and is not retried', ['error kept value', 'error dropped value', 'error not retried', 'current false on error'], { dropsFatal: true }, [
    a.write('x', '1'), a.ensure('x', '2'), a.settle(0, 'transient'), a.ensure('x', '2'), a.write('y', '1'), a.ensure('y', '2'), a.settle(0, 'fatal'),
  ]),
  build('evicted in-flight request stays pending and its error blocks retry', ['evicted in-flight pending', 'seed blocked by evicted in-flight', 'evicted in-flight error', 'error not retried'], { maxEntries: 1 }, [
    a.ensure('x', '1'), a.write('y', '1'), a.seed('x', '1'), a.settle(0, 'transient'), a.ensure('x', '1'),
  ]),
  build('superseded attempts skip or ignore their load', ['load skipped after abort', 'late settlement ignored'], {}, [
    a.ensure('x', '1', false), a.write('x', '2'), a.ensure('z', '1'), a.ensure('z', '2'), a.settle(0, 'resolve'),
  ]),
  build('viewer change cancels a route load', ['viewer change cleared', 'load cancelled'], { retainAcrossViewers: false }, [a.load('x', '1'), a.viewerChange(), a.settle(0, 'resolve')]),
  build('coalesced invalidation finishes the active read stale', ['coalesced invalidation in flight', 'coalesced settle stale'], { coalesce: true }, [
    a.write('x', '1'), a.invalidate('x'), a.ensure('x', '1'), a.invalidate('x'), a.settle(0, 'resolve'), a.ensure('x', '1'), a.settle(0, 'resolve'),
  ]),
  build('route load rethrows when a subscriber invalidates on error', ['error with reacting subscriber', 'load error after reentrant reaction'], {}, [a.subscribe('x', 'invalidator'), a.load('x', '1'), a.settle(0, 'transient')]),
  build('route load rethrows when a subscriber clears on error', ['error with reacting subscriber'], {}, [a.subscribe('x', 'clearer'), a.load('x', '1'), a.settle(0, 'transient')]),
  build('retention bounds unmounted values and keeps mounted ones readable', ['mounted beyond budget', 'retained eviction', 'writeIfUnchanged rejected'], { maxEntries: 2, maxWeight: 3 }, [
    a.subscribe('x', 'counter'), a.write('x', '1', 4), a.write('y', '1', 1), a.write('z', '1', 1), a.ensure('y', '1'), a.write('x', '2', 2), a.writeIfUnchanged('x', false), a.writeIfUnchanged('y', true),
  ]),
]
const states = [...new Set(constructed.flatMap((history) => history.enters))]
const histories = {
  arbitrary: historyArbitrary,
  states,
  measured: ['error without value'],
  runs: 60,
  fixedSeeds: [1],
  constructed,
  fixed: [{
    name: 'reentrant load error stays reached after a later unmounted failure',
    history: { options: roomy, actions: [a.subscribe('x', 'invalidator'), a.load('x', '1'), a.settle(0, 'transient'), a.unsubscribe('x'), a.ensure('x', '1'), a.settle(0, 'transient')] },
    enters: ['load error after reentrant reaction'],
  }],
}
const common = {
  histories,
  model: resourceModel,
  reached: (_history: ResourceHistory, _trace: ReadonlyArray<Observation>, expected: ResourceExpected) => expected.reached,
  driver,
}
const corruptStep = (index: number, change: (step: StepView) => StepView) => (trace: ReadonlyArray<Observation>) => {
  let seen = -1
  return trace.map((observation) => {
    if (observation.checkpoint !== 'step') return observation
    seen += 1
    return seen === index ? { ...observation, value: change(observation.value as StepView) } : observation
  })
}
const corruptFinal = (change: (final: FinalView) => FinalView) => (trace: ReadonlyArray<Observation>) =>
  trace.map((observation) => observation.checkpoint === 'final' ? { ...observation, value: change(observation.value as FinalView) } : observation)
const law = (statement: string, limits: string) => ({ statement, authority: lawAuthority, limits })
const sharedLimits = 'Three identities, versions 1 and 2, at most 20 actions; listeners react only to their own identity; writeIfUnchanged passes either the current snapshot or a structural copy; promise outcomes are compared after a final drain that resolves every outstanding load.'

oracleProperty({
  id: 'cached-resource request deduplication',
  law: law('For every identity and version, concurrent ensure and load calls, including ones a subscriber makes while ensure notifies that the request started, share one load invocation and settle with its result.', sharedLimits),
  owns: ['src/lib/cached-resource.ts#createCachedResource'],
  ...common,
  check: (_history, trace, expected) => judge('request deduplication', trace, expected,
    (step) => step.invocations.map(({ id, version }) => ({ id, version })), outcomesOf(['ensure', 'join'])),
  calibrations: [{
    name: 'subscriber join resolves without a value',
    law: 'request deduplication',
    history: { constructed: 'subscriber joins during the start notification' },
    corrupt: corruptFinal((final) => ({ ...final, outcomes: final.outcomes.map((outcome) => outcome.kind === 'join' ? { ...outcome, outcome: null } : outcome) })),
  }],
})

oracleProperty({
  id: 'cached-resource stale while revalidate',
  law: law('For every refresh, the retained value stays visible until the new value arrives; a failure keeps the previous value unless dropsValueOn(error) is true, records the error at the failed version, and that version is not loaded again without invalidate, even when the request was evicted before it failed.', sharedLimits),
  owns: ['src/lib/cached-resource.ts#createCachedResource'],
  ...common,
  check: (_history, trace, expected) => judge('stale while revalidate', trace, expected,
    each(({ value, error, version, stale }) => ({ value, error, version, stale })), null),
  calibrations: [{
    name: 'failed refresh loses the retained value',
    law: 'stale while revalidate',
    history: { constructed: 'refresh error keeps or drops the value and is not retried' },
    corrupt: corruptStep(2, (step) => ({ ...step, snapshots: { ...step.snapshots, x: { ...step.snapshots.x, value: null } } })),
  }],
})

oracleProperty({
  id: 'cached-resource cancellation',
  law: law('For every write, newer-version ensure, clear, removeMatching, non-coalescing invalidate, and viewer change on a viewer-scoped store, the active request is aborted, its late settlement changes nothing, and its load is never called when it was superseded before it started.', sharedLimits),
  owns: ['src/lib/cached-resource.ts#createCachedResource'],
  ...common,
  check: (_history, trace, expected) => judge('cancellation', trace, expected,
    (step) => ({ invocations: step.invocations, values: each(({ value, version }) => ({ value, version }))(step) }), null),
  calibrations: [{
    name: 'superseded request is not aborted',
    law: 'cancellation',
    history: { constructed: 'superseded attempts skip or ignore their load' },
    corrupt: corruptStep(3, (step) => ({ ...step, invocations: step.invocations.map((invocation) => ({ ...invocation, aborted: false })) })),
  }],
})

oracleProperty({
  id: 'cached-resource in-flight visibility',
  law: law('For every in-flight request, getSnapshot reports pending with the request version, even after the retained entry was evicted while unmounted, and seed never replaces it.', sharedLimits),
  owns: ['src/lib/cached-resource.ts#createCachedResource'],
  ...common,
  check: (_history, trace, expected) => judge('in-flight visibility', trace, expected,
    each(({ version, pending, value }) => ({ version, pending, value })), null),
  calibrations: [{
    name: 'evicted request looks idle',
    law: 'in-flight visibility',
    history: { constructed: 'evicted in-flight request stays pending and its error blocks retry' },
    corrupt: corruptStep(1, (step) => ({ ...step, snapshots: { ...step.snapshots, x: { value: null, error: null, version: null, stale: true, pending: false } } })),
  }],
})

oracleProperty({
  id: 'cached-resource coalesced invalidation',
  law: law('For every invalidation of an in-flight request on a coalescing store, the request keeps running unaborted and settles stale, so exactly one later ensure loads again.', sharedLimits),
  owns: ['src/lib/cached-resource.ts#createCachedResource'],
  ...common,
  check: (_history, trace, expected) => judge('coalesced invalidation', trace, expected,
    (step) => ({ invocations: step.invocations, flags: each(({ stale, pending }) => ({ stale, pending }))(step) }), null),
  calibrations: [{
    name: 'coalesced read settles fresh',
    law: 'coalesced invalidation',
    history: { constructed: 'coalesced invalidation finishes the active read stale' },
    corrupt: corruptStep(4, (step) => ({ ...step, snapshots: { ...step.snapshots, x: { ...step.snapshots.x, stale: false } } })),
  }],
})

oracleProperty({
  id: 'cached-resource load error fidelity',
  law: law('For every load call, the promise resolves with the joined request value, rejects with the original error when that request fails even if a subscriber invalidates or clears on the failure, and rejects with Error("Resource is no longer available.") when the request is cancelled.', sharedLimits),
  owns: ['src/lib/cached-resource.ts#createCachedResource'],
  ...common,
  check: (_history, trace, expected) => judge('load error fidelity', trace, expected, null, outcomesOf(['load'])),
  calibrations: [
    {
      name: 'failed route load reports unavailability',
      law: 'load error fidelity',
      history: { constructed: 'route load rethrows when a subscriber invalidates on error' },
      corrupt: corruptFinal((final) => ({ ...final, outcomes: final.outcomes.map((outcome) => ({ ...outcome, outcome: 'error:Resource is no longer available.' })) })),
    },
    {
      name: 'failed route load clones error instead of preserving identity',
      law: 'load error fidelity',
      history: { constructed: 'route load rethrows when a subscriber invalidates on error' },
      corrupt: corruptFinal((final) => ({ ...final, outcomes: final.outcomes.map((outcome) => ({ ...outcome, outcome: outcome.outcome?.replace(/^error:/, 'cloned-error:') ?? outcome.outcome })) })),
    },
  ],
})

oracleProperty({
  id: 'cached-resource currency and retention',
  law: law('For every history, isCurrent(id, version) is true only for the active request version or a fresh error-free snapshot at that version; unmounted retention stays within maxEntries and maxWeight while mounted values stay readable; listeners are notified once per publish, removal, or clear; writeIfUnchanged writes only the current snapshot; getServerSnapshot stays one empty snapshot; and each value object is weighed once.', sharedLimits),
  owns: ['src/lib/cached-resource.ts#createCachedResource'],
  ...common,
  check: (_history, trace, expected) => judge('currency and retention', trace, expected,
    (step) => ({ result: step.result, current: step.current, stats: step.stats, peeks: step.peeks, notifications: step.notifications, snapshots: step.snapshots }),
    (final) => ({ weighed: final.weighed, server: final.server })),
  calibrations: [{
    name: 'failed version still reads as current',
    law: 'currency and retention',
    history: { constructed: 'refresh error keeps or drops the value and is not retried' },
    corrupt: corruptStep(2, (step) => ({ ...step, current: { ...step.current, x: [false, true] } })),
  }],
})
