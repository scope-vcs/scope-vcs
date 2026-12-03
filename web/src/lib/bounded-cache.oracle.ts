import fc from 'fast-check'
import { differs, oracleProperty, pass, type Observation, type Verdict } from '@tanstack/oracles'
import { createBoundedCache } from './bounded-cache'

type CacheKey = 'a' | 'b' | 'c' | 'd'
type WeightSpec = number | 'throw'
type CacheAction =
  | { kind: 'set'; key: CacheKey; weight: WeightSpec }
  | { kind: 'get' | 'peek' | 'delete'; key: CacheKey }
  | { kind: 'clear' }
type CacheHistory = {
  maxEntries: number
  maxWeight: number | null
  weighted: boolean
  actions: ReadonlyArray<CacheAction>
}
type CachedValue = { id: number; weight: WeightSpec }
type CallResult = { returned: unknown } | { threw: string; message?: string }
type Snapshot = { result: CallResult; entries: Array<[CacheKey, number]>; stats: { entries: number; totalWeight: number } }
type StepCase =
  | 'evict by entries'
  | 'evict by weight'
  | 'oversized new key'
  | 'oversized replace'
  | 'zero entry limit'
  | 'invalid weight'
  | 'throwing weightOf replace'
  | 'throwing weightOf'
  | 'peek keeps order'
  | 'get refreshes order'
  | 'plain'
type ModelEntry = { key: CacheKey; id: number; weight: number }
type Expected = { created: CallResult; steps: Array<Snapshot & { case: StepCase; action: CacheAction }> }

const keys: ReadonlyArray<CacheKey> = ['a', 'b', 'c', 'd']
const validWeights = [0, -0, 0.25, 0.5, 1, 1.5, 2, 3, 4, 6]
const invalidWeights = [Number.NaN, -1, -0.25, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY]
const weightOfFailure = 'weightOf failed for the oracle value'
const lawAuthority = 'Decision by Adam Blumoff (GitHub adamblumoff), 2026-12-03: approved bounded-cache laws L1-L5, oversized entries per decision 2a'

const keyArbitrary = fc.constantFrom(...keys)
const weightArbitrary: fc.Arbitrary<WeightSpec> = fc.oneof(
  { weight: 6, arbitrary: fc.constantFrom(...validWeights) },
  { weight: 1, arbitrary: fc.constantFrom<WeightSpec>('throw', ...invalidWeights) },
)
const actionArbitrary: fc.Arbitrary<CacheAction> = fc.oneof(
  { weight: 5, arbitrary: fc.record({ kind: fc.constant('set' as const), key: keyArbitrary, weight: weightArbitrary }) },
  { weight: 4, arbitrary: fc.record({ kind: fc.constantFrom('get' as const, 'peek' as const, 'delete' as const), key: keyArbitrary }) },
  { weight: 1, arbitrary: fc.record({ kind: fc.constant('clear' as const) }) },
)
const historyArbitrary: fc.Arbitrary<CacheHistory> = fc.record({
  maxEntries: fc.oneof(
    { weight: 8, arbitrary: fc.integer({ min: 0, max: 4 }) },
    { weight: 1, arbitrary: fc.constantFrom(-1, -0, 1.5, Number.NaN, Number.POSITIVE_INFINITY) },
  ),
  maxWeight: fc.oneof(
    { weight: 4, arbitrary: fc.constant(null) },
    { weight: 6, arbitrary: fc.constantFrom(0, 1, 2.5, 4, 6, Number.POSITIVE_INFINITY) },
    { weight: 1, arbitrary: fc.constantFrom(Number.NaN, -1, Number.NEGATIVE_INFINITY) },
  ),
  weighted: fc.boolean(),
  actions: fc.array(actionArbitrary, { maxLength: 24 }),
})

const validEntryLimit = (maxEntries: number) => Number.isInteger(maxEntries) && maxEntries >= 0
const validWeightLimit = (maxWeight: number) => maxWeight === Number.POSITIVE_INFINITY || (Number.isFinite(maxWeight) && maxWeight >= 0)
const validWeight = (weight: number) => Number.isFinite(weight) && weight >= 0

function stepModel(history: CacheHistory, order: ReadonlyArray<ModelEntry>, action: CacheAction, id: number) {
  const maxWeight = history.maxWeight ?? Number.POSITIVE_INFINITY
  const present = order.find((entry) => entry.key === ('key' in action ? action.key : null))
  const without = order.filter((entry) => entry !== present)
  switch (action.kind) {
    case 'clear':
      return { order: [], result: { returned: undefined }, case: 'plain' as StepCase }
    case 'delete':
      return { order: without, result: { returned: present !== undefined }, case: 'plain' as StepCase }
    case 'peek':
      return { order, result: { returned: present?.id }, case: present && order.length > 1 ? 'peek keeps order' as const : 'plain' as const }
    case 'get':
      return {
        order: present ? [...without, present] : order,
        result: { returned: present?.id },
        case: present && order.at(-1) !== present ? 'get refreshes order' as const : 'plain' as const,
      }
    case 'set': {
      const weight = history.weighted ? action.weight : 0
      if (weight === 'throw') {
        return { order, result: { threw: 'Error', message: weightOfFailure }, case: present ? 'throwing weightOf replace' as const : 'throwing weightOf' as const }
      }
      if (!validWeight(weight)) return { order, result: { threw: 'RangeError' }, case: 'invalid weight' as const }
      if (history.maxEntries === 0) return { order: without, result: { returned: undefined }, case: 'zero entry limit' as const }
      if (weight > maxWeight) return { order: without, result: { returned: undefined }, case: present ? 'oversized replace' as const : 'oversized new key' as const }
      const grown = [...without, { key: action.key, id, weight }]
      let caseName: StepCase = 'plain'
      while (grown.length > history.maxEntries || sum(grown) > maxWeight) {
        caseName = grown.length > history.maxEntries ? 'evict by entries' : 'evict by weight'
        grown.shift()
      }
      return { order: grown, result: { returned: undefined }, case: caseName }
    }
  }
}

const sum = (order: ReadonlyArray<ModelEntry>) => order.reduce((total, entry) => total + entry.weight, 0)

function model(history: CacheHistory): Expected {
  const maxWeight = history.maxWeight ?? Number.POSITIVE_INFINITY
  if (!validEntryLimit(history.maxEntries) || !validWeightLimit(maxWeight)) return { created: { threw: 'RangeError' }, steps: [] }
  let order: ReadonlyArray<ModelEntry> = []
  const steps = history.actions.map((action, id) => {
    const next = stepModel(history, order, action, id)
    order = next.order
    return {
      action,
      case: next.case,
      result: next.result,
      entries: order.map((entry): [CacheKey, number] => [entry.key, entry.id]),
      stats: { entries: order.length, totalWeight: sum(order) },
    }
  })
  return { created: { returned: 'cache' }, steps }
}

function call(run: () => unknown): CallResult {
  try {
    return { returned: run() }
  } catch (error) {
    return error instanceof Error ? { threw: error.name, message: error.message } : { threw: String(error) }
  }
}

function driver(history: CacheHistory, observe: (checkpoint: string, value: unknown) => void) {
  const weightOf = (value: CachedValue) => {
    if (value.weight === 'throw') throw new Error(weightOfFailure)
    return value.weight
  }
  let cache: ReturnType<typeof createBoundedCache<CacheKey, CachedValue>> | undefined
  const created = call(() => {
    cache = createBoundedCache<CacheKey, CachedValue>({
      maxEntries: history.maxEntries,
      ...(history.maxWeight === null ? {} : { maxWeight: history.maxWeight }),
      ...(history.weighted ? { weightOf } : {}),
    })
    return 'cache'
  })
  observe('created', created)
  if (!cache) return
  const live = cache
  history.actions.forEach((action, id) => {
    const result = call(() => {
      switch (action.kind) {
        case 'set': return live.set(action.key, { id, weight: action.weight })
        case 'get': return live.get(action.key)?.id
        case 'peek': return live.peek(action.key)?.id
        case 'delete': return live.delete(action.key)
        case 'clear': return live.clear()
      }
    })
    const entries = call(() => live.keys().map((key): [CacheKey, number | undefined] => [key, live.peek(key)?.id]))
    const stats = call(() => live.stats())
    observe('step', { result, entries: 'returned' in entries ? entries.returned : entries, stats: 'returned' in stats ? stats.returned : stats })
  })
}

type Projection = (snapshot: Snapshot, step: Expected['steps'][number]) => unknown
const stepObservations = (trace: ReadonlyArray<Observation>) => trace.filter((observation) => observation.checkpoint === 'step').map((observation) => observation.value)
const createdObservation = (trace: ReadonlyArray<Observation>) => trace.find((observation) => observation.checkpoint === 'created')?.value

const comparableResult = (expected: CallResult, actual: unknown) => {
  if ('threw' in expected && expected.message === undefined && typeof actual === 'object' && actual !== null && 'threw' in actual) {
    return { threw: actual.threw }
  }
  return actual
}

function compareSteps(law: string, trace: ReadonlyArray<Observation>, expected: Expected, applies: (step: Expected['steps'][number]) => boolean, project: Projection, compareCreated: boolean): Verdict {
  if (compareCreated) {
    const created = differs('created', law, comparableResult(expected.created, createdObservation(trace)), expected.created)
    if (created) return created
  } else if ('threw' in expected.created) {
    return pass
  }
  const actual = stepObservations(trace)
  const length = differs('step', law, actual.length, expected.steps.length, 'the number of observed steps differs from the plan')
  if (length) return length
  for (const [index, step] of expected.steps.entries()) {
    if (!applies(step)) continue
    const observed = actual[index] as Snapshot
    const shaped = { ...observed, result: comparableResult(step.result, observed.result) as CallResult }
    const verdict = differs('step', law, { index, action: step.action, value: project(shaped, step) }, { index, action: step.action, value: project(step, step) })
    if (verdict) return verdict
  }
  return pass
}

const states: ReadonlyArray<StepCase> = [
  'evict by entries', 'evict by weight', 'oversized new key', 'oversized replace', 'zero entry limit',
  'invalid weight', 'throwing weightOf replace', 'throwing weightOf', 'peek keeps order', 'get refreshes order',
]
const reached = (_history: CacheHistory, _trace: ReadonlyArray<Observation>, expected: Expected) => [
  ...('threw' in expected.created ? ['invalid limit'] : []),
  ...expected.steps.map((step) => step.case).filter((name) => name !== 'plain'),
]

const set = (key: CacheKey, weight: WeightSpec): CacheAction => ({ kind: 'set', key, weight })
const construct = (name: string, enters: ReadonlyArray<string>, build: (base: CacheHistory) => CacheHistory) => ({ name, enters, build })
const constructed = [
  construct('entry limit evicts the least recent key', ['evict by entries', 'get refreshes order', 'peek keeps order'], (base) => ({
    ...base, maxEntries: 2, maxWeight: null,
    actions: [set('a', 1), set('b', 1), { kind: 'get', key: 'a' }, { kind: 'peek', key: 'b' }, set('c', 1), ...base.actions.slice(0, 8)],
  })),
  construct('weight limit evicts until the total fits', ['evict by weight'], (base) => ({
    ...base, maxEntries: 4, maxWeight: 4, weighted: true,
    actions: [set('a', 2), set('b', 1.5), set('c', 2), ...base.actions.slice(0, 8)],
  })),
  construct('oversized value is not retained and spares neighbours', ['oversized new key', 'oversized replace'], (base) => ({
    ...base, maxEntries: 4, maxWeight: 2.5, weighted: true,
    actions: [set('a', 1), set('b', 1), set('c', 6), set('a', 3), ...base.actions.slice(0, 8)],
  })),
  construct('zero entry limit retains nothing', ['zero entry limit'], (base) => ({
    ...base, maxEntries: 0, maxWeight: null,
    actions: [set('a', 0), set('b', 1), ...base.actions.slice(0, 8)],
  })),
  construct('invalid weights are rejected without mutation', ['invalid weight'], (base) => ({
    ...base, maxEntries: 3, maxWeight: null, weighted: true,
    actions: [set('a', 1), set('a', Number.NaN), set('b', -1), set('c', Number.POSITIVE_INFINITY), ...base.actions.slice(0, 8)],
  })),
  construct('throwing weightOf leaves the cache unchanged', ['throwing weightOf replace', 'throwing weightOf'], (base) => ({
    ...base, maxEntries: 3, maxWeight: 4, weighted: true,
    actions: [set('a', 1), set('b', 2), set('a', 'throw'), set('c', 'throw'), ...base.actions.slice(0, 8)],
  })),
  construct('invalid limits are rejected at creation', ['invalid limit'], (base) => ({
    ...base, maxEntries: Number.isInteger(base.maxEntries) && base.maxEntries >= 0 ? 1.5 : base.maxEntries,
  })),
]

const common = {
  histories: {
    arbitrary: historyArbitrary,
    states: [...states, 'invalid limit'],
    runs: 150,
    fixedSeeds: [1],
    constructed,
  },
  model,
  reached,
  driver,
}

const stepNamed = (name: string) => ({ constructed: name })

oracleProperty({
  id: 'bounded-cache entry limit',
  owns: ['src/lib/bounded-cache.ts#createBoundedCache'],
  law: {
    statement: 'For every cache, createBoundedCache throws RangeError unless maxEntries is a non-negative integer, and after every call stats().entries equals the number of retained keys and never exceeds maxEntries.',
    authority: lawAuthority,
    limits: 'Keys are four strings; maxEntries ranges over 0..4 plus -1, -0, 1.5, NaN and Infinity.',
  },
  ...common,
  check: (_history, trace, expected) => compareSteps('entry limit', trace, expected, () => true, (step) => step.stats.entries, true),
  calibrations: [{
    name: 'one more entry than retained',
    law: 'entry limit',
    history: stepNamed('entry limit evicts the least recent key'),
    corrupt: (trace) => trace.map((observation) => observation.checkpoint === 'step'
      ? { ...observation, value: { ...(observation.value as Snapshot), stats: { ...(observation.value as Snapshot).stats, entries: (observation.value as Snapshot).stats.entries + 1 } } }
      : observation),
  }],
})

oracleProperty({
  id: 'bounded-cache weight limit',
  owns: ['src/lib/bounded-cache.ts#createBoundedCache'],
  law: {
    statement: 'For every cache, createBoundedCache throws RangeError when maxWeight is NaN or negative; stats().totalWeight always equals the sum of retained weights and never exceeds maxWeight; set throws RangeError, leaving every entry in place, when weightOf returns a non-finite or negative weight.',
    authority: lawAuthority,
    limits: 'Weights are quarter multiples so floating sums are exact; arbitrary fractional weights can make an incrementally kept total differ from a fresh sum by rounding.',
  },
  ...common,
  check: (_history, trace, expected) => compareSteps('weight limit', trace, expected,
    () => true,
    (snapshot, step) => step.case === 'invalid weight'
      ? { result: snapshot.result, entries: snapshot.entries, totalWeight: snapshot.stats.totalWeight }
      : snapshot.stats.totalWeight,
    true),
  calibrations: [{
    name: 'invalid weight replaces the entry anyway',
    law: 'weight limit',
    history: stepNamed('invalid weights are rejected without mutation'),
    corrupt: (trace) => trace.map((observation, index) => index === 2
      ? { ...observation, value: { ...(observation.value as Snapshot), entries: [] } }
      : observation),
  }],
})

oracleProperty({
  id: 'bounded-cache oversized entries',
  owns: ['src/lib/bounded-cache.ts#createBoundedCache'],
  law: {
    statement: 'For every set whose weight exceeds maxWeight, or any set when maxEntries is 0, the call returns, the value is not retained, a previous entry for that key is removed, and every other retained entry stays in place in the same order.',
    authority: lawAuthority,
    limits: 'Oversized replacement is observed through keys() and peek of every retained key after the call.',
  },
  ...common,
  check: (_history, trace, expected) => compareSteps('oversized entries', trace, expected,
    (step) => step.case === 'oversized new key' || step.case === 'oversized replace' || step.case === 'zero entry limit',
    (snapshot) => ({ result: snapshot.result, entries: snapshot.entries }),
    false),
  calibrations: [{
    name: 'oversized value evicts its neighbours',
    law: 'oversized entries',
    history: stepNamed('oversized value is not retained and spares neighbours'),
    corrupt: (trace) => trace.map((observation, index) => index === 3
      ? { ...observation, value: { ...(observation.value as Snapshot), entries: [] } }
      : observation),
  }],
})

oracleProperty({
  id: 'bounded-cache recency order',
  owns: ['src/lib/bounded-cache.ts#createBoundedCache'],
  law: {
    statement: 'For every history, the cache behaves as a list ordered from least to most recently set or got: set and get move a key to the end, peek reads without moving it, delete and clear remove keys, keys() lists the order, and eviction drops from the front.',
    authority: lawAuthority,
    limits: 'Values are compared by identity id; peek is judged by its own calls, since the driver reads every retained key with peek in list order, which leaves a moving peek unchanged.',
  },
  ...common,
  check: (_history, trace, expected) => compareSteps('recency order', trace, expected, () => true,
    (snapshot, step) => step.action.kind === 'set' ? snapshot.entries : { result: snapshot.result, entries: snapshot.entries },
    false),
  calibrations: [{
    name: 'get does not refresh recency',
    law: 'recency order',
    history: stepNamed('entry limit evicts the least recent key'),
    corrupt: (trace) => trace.map((observation, index) => index === 3
      ? { ...observation, value: { ...(observation.value as Snapshot), entries: [...(observation.value as Snapshot).entries].reverse() } }
      : observation),
  }],
})

oracleProperty({
  id: 'bounded-cache atomic replace',
  owns: ['src/lib/bounded-cache.ts#createBoundedCache'],
  law: {
    statement: 'For every set whose weightOf throws, set rethrows that same error and the cache keeps every entry, including the previous entry for the key, with the same order and totalWeight.',
    authority: lawAuthority,
    limits: 'The thrown error is identified by name and message.',
  },
  ...common,
  check: (_history, trace, expected) => compareSteps('atomic replace', trace, expected,
    (step) => step.case === 'throwing weightOf' || step.case === 'throwing weightOf replace',
    (snapshot) => ({ result: snapshot.result, entries: snapshot.entries, stats: snapshot.stats }),
    false),
  calibrations: [{
    name: 'throwing weightOf drops the previous entry',
    law: 'atomic replace',
    history: stepNamed('throwing weightOf leaves the cache unchanged'),
    corrupt: (trace) => trace.map((observation, index) => index === 3
      ? { ...observation, value: { ...(observation.value as Snapshot), entries: (observation.value as Snapshot).entries.slice(1) } }
      : observation),
  }],
})
