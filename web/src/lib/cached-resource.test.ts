import assert from 'node:assert/strict'
import test, { mock } from 'node:test'
import { createCachedResource } from './cached-resource'
import './page-state-test-fixtures'
import { resetViewerState } from './viewer-state'

type Value = { text: string }
const value = (text: string): Value => ({ text })
let resources = 0
const resource = () => createCachedResource<Value>({ name: `resource-${resources += 1}`, maxEntries: 4 })

test('subscribers share one request which survives leaving and returning', async () => {
  const store = resource()
  const response = deferred<Value>()
  let requests = 0
  let firstUpdates = 0
  let secondUpdates = 0
  let signal!: AbortSignal
  const load = (nextSignal: AbortSignal) => {
    requests++
    signal = nextSignal
    return response.promise
  }
  const leaveFirst = store.subscribe('repo', () => firstUpdates++)
  const leaveSecond = store.subscribe('repo', () => secondUpdates++)
  const first = store.ensure('repo', '1', load)
  const second = store.ensure('repo', '1', load)
  assert.equal(first, second)
  await Promise.resolve()
  leaveFirst()
  leaveSecond()
  assert.equal(signal.aborted, false)
  const previousFirstUpdates = firstUpdates
  const previousSecondUpdates = secondUpdates
  response.resolve(value('retained'))
  await first
  assert.equal(firstUpdates, previousFirstUpdates)
  assert.equal(secondUpdates, previousSecondUpdates)
  assert.deepEqual(store.getSnapshot('repo').value, value('retained'))
  const leaveReturn = store.subscribe('repo', () => {})
  await store.ensure('repo', '1', load)
  assert.equal(requests, 1)
  leaveReturn()
})

test('revision refresh preserves displayed value until the new value is ready', async () => {
  const store = resource()
  store.write('repo', value('old'), '1')
  const response = deferred<Value>()
  const refresh = store.ensure('repo', '2', () => response.promise)
  assert.deepEqual(store.getSnapshot('repo').value, value('old'))
  assert.equal(store.getSnapshot('repo').pending, true)
  response.resolve(value('new'))
  await refresh
  assert.deepEqual(store.getSnapshot('repo').value, value('new'))
  assert.equal(store.getSnapshot('repo').version, '2')
  assert.equal(store.getSnapshot('repo').pending, false)
})

test('invalidation marks the retained result stale and allows the same revision to reload', async () => {
  const store = resource()
  store.write('repo', value('before'), '1')
  let updates = 0
  store.subscribe('repo', () => updates++)
  store.invalidate('repo')
  assert.equal(updates, 1)
  assert.deepEqual(store.getSnapshot('repo').value, value('before'))
  assert.equal(store.getSnapshot('repo').stale, true)
  await store.ensure('repo', '1', async () => value('after'))
  assert.deepEqual(store.getSnapshot('repo').value, value('after'))
  assert.equal(store.getSnapshot('repo').stale, false)
})

test('a replaced revision aborts its old request and ignores its late success', async () => {
  const store = resource()
  const old = deferred<Value>()
  let oldSignal!: AbortSignal
  const first = store.ensure('repo', '1', (signal) => {
    oldSignal = signal
    return old.promise
  })
  await Promise.resolve()
  await store.ensure('repo', '2', async () => value('current'))
  assert.equal(oldSignal.aborted, true)
  old.resolve(value('obsolete'))
  await first
  assert.deepEqual(store.getSnapshot('repo').value, value('current'))
  assert.equal(store.getSnapshot('repo').version, '2')
})

test('a refresh error retains the successful result and explicit retry recovers', async () => {
  const store = resource()
  store.write('repo', value('retained'), '1')
  const failure = new Error('offline')
  await store.ensure('repo', '2', async () => { throw failure })
  assert.deepEqual(store.getSnapshot('repo').value, value('retained'))
  assert.equal(store.getSnapshot('repo').error, failure)
  assert.equal(store.getSnapshot('repo').pending, false)
  const unexpectedRetry = mock.fn(async () => { throw new Error('unexpected retry') })
  await store.ensure('repo', '2', unexpectedRetry)
  assert.equal(unexpectedRetry.mock.callCount(), 0)
  store.invalidate('repo')
  await store.ensure('repo', '2', async () => value('recovered'))
  assert.deepEqual(store.getSnapshot('repo').value, value('recovered'))
  assert.equal(store.getSnapshot('repo').error, null)
})

test('identities keep values, requests, and notifications separate', async () => {
  const store = resource()
  let firstUpdates = 0
  let otherUpdates = 0
  store.subscribe('viewer-1:repo-1:member', () => firstUpdates++)
  store.subscribe('viewer-2:repo-1:guest', () => otherUpdates++)
  const first = store.ensure('viewer-1:repo-1:member', '1', async () => value('private'))
  const other = store.ensure('viewer-2:repo-1:guest', '1', async () => value('public'))
  assert.notEqual(first, other)
  await Promise.all([first, other])
  assert.deepEqual(store.peek('viewer-1:repo-1:member'), value('private'))
  assert.deepEqual(store.peek('viewer-2:repo-1:guest'), value('public'))
  assert.equal(firstUpdates, 2)
  assert.equal(otherUpdates, 2)
  store.invalidate('viewer-1:repo-1:member')
  assert.equal(firstUpdates, 3)
  assert.equal(otherUpdates, 2)
  assert.equal(store.getSnapshot('viewer-2:repo-1:guest').stale, false)
})

test('retention evicts least recently read resources by entry and weight limits', async () => {
  const store = createCachedResource<Value>({
    name: 'weighted',
    maxEntries: 2, maxWeight: 6, weightOf: (item) => item.text.length,
  })
  store.write('a', value('aa'))
  store.write('b', value('bb'))
  await store.ensure('a', '', async () => value('unused'))
  store.write('c', value('cc'))
  assert.equal(store.peek('b'), null)
  assert.deepEqual(store.peek('a'), value('aa'))
  store.write('d', value('ddddd'))
  assert.equal(store.peek('a'), null)
  assert.equal(store.peek('c'), null)
  assert.deepEqual(store.stats(), { entries: 1, totalWeight: 5 })
})

test('a preload too heavy to retain reaches the first view that subscribes', async () => {
  const store = createCachedResource<Value>({ name: 'heavy', maxEntries: 2, maxWeight: 4, weightOf: (item) => item.text.length })
  let requests = 0
  const load = async () => {
    requests++
    return value('oversized')
  }
  await store.ensure('repo', '1', load)
  const leave = store.subscribe('repo', () => {})
  assert.deepEqual(store.getSnapshot('repo').value, value('oversized'))
  await store.ensure('repo', '1', load)
  assert.equal(requests, 1)
  leave()
})

test('a newer value replaces a heavy handoff, which never returns after eviction', () => {
  const store = createCachedResource<Value>({ name: 'oversized', maxEntries: 1, maxWeight: 4, weightOf: (item) => item.text.length })
  store.write('repo', value('oversized'))
  store.write('repo', value('new'))
  store.write('other', value('x'))
  assert.equal(store.peek('repo'), null)
})

test('writing authoritative data cancels and supersedes a pending load', async () => {
  const store = resource()
  const old = deferred<Value>()
  const pending = store.ensure('repo', '1', () => old.promise)
  await Promise.resolve()
  store.write('repo', value('mutation result'), '2')
  old.resolve(value('pre-mutation response'))
  await pending
  assert.deepEqual(store.getSnapshot('repo').value, value('mutation result'))
  assert.equal(store.getSnapshot('repo').version, '2')
})

test('a viewer change clears every resource except app-wide ones', async () => {
  const viewer = resource()
  const app = createCachedResource<Value>({ name: 'app', maxEntries: 1, retainAcrossViewers: true })
  const response = deferred<Value>()
  const pending = viewer.load('repo', '1', () => response.promise)
  app.write('config', value('app'))
  await Promise.resolve()
  resetViewerState()
  response.resolve(value('previous viewer'))
  await assert.rejects(pending, /no longer available/)
  assert.equal(viewer.peek('repo'), null)
  assert.deepEqual(app.peek('config'), value('app'))
})

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (error: unknown) => void
  const promise = new Promise<T>((nextResolve, nextReject) => {
    resolve = nextResolve
    reject = nextReject
  })
  return { promise, reject, resolve }
}

test('route loaders and mounted views share the same pending request', async () => {
  const store = resource()
  const response = deferred<Value>()
  let requests = 0
  const load = () => { requests++; return response.promise }
  const route = store.load('repo', '1', load)
  const view = store.ensure('repo', '1', load)
  response.resolve(value('shared'))
  assert.deepEqual(await route, value('shared'))
  await view
  assert.equal(requests, 1)
  assert.deepEqual(await store.load('repo', '1', load), value('shared'))
  assert.equal(requests, 1)
})


test('work nobody waits for any more stops only when the last watcher is gone for good', async () => {
  const store = createCachedResource<Value>({ name: `resource-${resources += 1}`, maxEntries: 4, stopsUnwatched: true })
  let signal!: AbortSignal
  const leaveFirst = store.subscribe('text', () => {})
  const leaveSecond = store.subscribe('text', () => {})
  void store.ensure('text', '', (nextSignal) => {
    signal = nextSignal
    return new Promise(() => {})
  })
  await Promise.resolve()
  leaveFirst()
  await Promise.resolve()
  assert.equal(signal.aborted, false)
  leaveSecond()
  const leaveAgain = store.subscribe('text', () => {})
  await Promise.resolve()
  assert.equal(signal.aborted, false)
  leaveAgain()
  await Promise.resolve()
  assert.equal(signal.aborted, true)
  assert.equal(store.getSnapshot('text').pending, false)
})
