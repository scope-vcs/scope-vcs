import assert from 'node:assert/strict'
import test from 'node:test'
import { createRequestTabStore, type RequestTabChannel, type RequestTabStore } from './request-tab-store'

const location = (id: string) => ({ pathname: `/adam/demo/requests/${id}`, search: {}, hash: '' })
const tabIds = (store: RequestTabStore) =>
  store.getSnapshot().tabs.map((tab) => `${tab.id}${tab.arrivedFromExternal ? '!' : ''}`)

function nextChange(store: RequestTabStore) {
  return new Promise<void>((resolve) => {
    const unsubscribe = store.subscribe(() => {
      unsubscribe()
      resolve()
    })
  })
}

function createQueuedBus() {
  const endpoints = new Set<{ deliver: (data: unknown) => void }>()
  const queue: Array<{ from: { deliver: (data: unknown) => void }; data: unknown }> = []
  let delivered = 0

  function connect(): RequestTabChannel {
    const listeners = new Set<(event: MessageEvent) => void>()
    const endpoint = {
      deliver(data: unknown) {
        const event = { data } as MessageEvent
        for (const listener of listeners) listener(event)
      },
    }
    endpoints.add(endpoint)
    const channel: RequestTabChannel = {
      addEventListener(_type: string, listener: EventListenerOrEventListenerObject) {
        if (typeof listener === 'function') listeners.add(listener as (event: MessageEvent) => void)
      },
      removeEventListener(_type: string, listener: EventListenerOrEventListenerObject) {
        if (typeof listener === 'function') listeners.delete(listener as (event: MessageEvent) => void)
      },
      postMessage(data: unknown) {
        queue.push({ from: endpoint, data: structuredClone(data) })
      },
      close() {
        endpoints.delete(endpoint)
        listeners.clear()
      },
    }
    return channel
  }

  function flush(limit = 32) {
    while (queue.length > 0) {
      if (delivered >= limit) throw new Error(`channel did not settle after ${limit} deliveries`)
      const next = queue.shift()!
      delivered += 1
      for (const endpoint of endpoints) {
        if (endpoint !== next.from) endpoint.deliver(next.data)
      }
    }
    return delivered
  }

  return { connect, flush }
}

test('browser windows share one repository scope tab list without leaking it to another scope', async (t) => {
  const storage = new Map<string, string>()
  const origin = {
    getItem: (key: string) => storage.get(key) ?? null,
    setItem: (key: string, value: string) => void storage.set(key, value),
  }
  const stores: RequestTabStore[] = []
  const open = (scope: string) => {
    const store = createRequestTabStore(scope, {
      storage: origin,
      channel: new BroadcastChannel('scope:request-tabs'),
      storageEvents: null,
    })
    stores.push(store)
    return store
  }
  t.after(() => {
    for (const store of stores) store.dispose()
  })

  const first = open('repo-a')
  const otherScope = open('repo-b')
  first.visit('one', location('one'), 'pinned')
  first.visit('two', location('two'), 'preview')

  const arriving = open('repo-a')
  assert.deepEqual(tabIds(arriving), ['one', 'two'])
  const received = nextChange(first)
  arriving.visit('three', location('three'), 'arrival')
  await received

  assert.deepEqual(tabIds(first), ['one', 'two', 'three!'])
  assert.equal(first.getSnapshot().activeId, 'two')
  assert.equal(arriving.getSnapshot().activeId, 'three')
  assert.deepEqual(tabIds(arriving), ['one', 'two', 'three'])

  const closed = nextChange(arriving)
  first.close('one')
  await closed
  assert.deepEqual(tabIds(arriving), ['two', 'three'])

  assert.deepEqual(tabIds(otherScope), [])
  assert.deepEqual(tabIds(open('repo-b')), [])
  assert.deepEqual(tabIds(open('repo-a')), ['two', 'three'])
})

test('concurrent tab opens converge across windows without dropping tabs or looping on metadata', (t) => {
  const bus = createQueuedBus()
  const first = createRequestTabStore('repo-c', { storage: null, channel: bus.connect(), storageEvents: null })
  const second = createRequestTabStore('repo-c', { storage: null, channel: bus.connect(), storageEvents: null })
  t.after(() => {
    first.dispose()
    second.dispose()
  })

  const closedInSecond: Array<string | null> = []
  second.onActiveClosed((next) => closedInSecond.push(next?.id ?? null))

  first.visit('one', location('one'), 'arrival')
  second.visit('two', location('two'), 'arrival')
  bus.flush()

  assert.deepEqual(tabIds(first), ['one', 'two!'])
  assert.deepEqual(tabIds(second), ['one!', 'two'])

  first.refresh([{ id: 'one', title: 'Updated in first', handle: '#1', stateMark: 'ready' }])
  second.subscribe(() => {
    second.refresh([{ id: 'one', title: 'Stale in second', handle: '#1', stateMark: 'idle' }], {
      fillMissingOnly: true,
    })
  })
  bus.flush()
  assert.equal(second.getSnapshot().tabs.find((tab) => tab.id === 'one')?.title, 'Updated in first')

  first.close('two')
  bus.flush()
  assert.deepEqual(closedInSecond, ['one'])
  assert.deepEqual(tabIds(second), ['one!'])

  const storage = new Map<string, string>()
  const sharedStorage = {
    getItem: (key: string) => storage.get(key) ?? null,
    setItem: (key: string, value: string) => void storage.set(key, value),
  }
  const bus2 = createQueuedBus()
  const owner = createRequestTabStore('repo-d', { storage: sharedStorage, channel: bus2.connect(), storageEvents: null })
  const viewer = createRequestTabStore('repo-d', { storage: sharedStorage, channel: bus2.connect(), storageEvents: null })
  t.after(() => {
    owner.dispose()
    viewer.dispose()
  })
  viewer.visit('alpha', location('alpha'), 'pinned')
  viewer.visit('beta', location('beta'), 'pinned')
  viewer.visit('gamma', location('gamma'), 'pinned')
  viewer.visit('alpha', location('alpha'), 'pinned')
  bus2.flush()
  let viewerChanges = 0
  const viewerCloses: Array<string | null> = []
  viewer.subscribe(() => {
    viewerChanges += 1
  })
  viewer.onActiveClosed((next) => viewerCloses.push(next?.id ?? null))
  owner.close('alpha')
  viewer.close('gamma')
  assert.equal(viewerChanges, 1)
  assert.deepEqual(viewerCloses, ['beta'])
  assert.deepEqual(tabIds(viewer), ['beta'])
  bus2.flush()
  assert.deepEqual(viewerCloses, ['beta'])
  owner.close('beta')
  viewer.refresh([])
  assert.deepEqual(viewerCloses, ['beta', null])
  bus2.flush()
  assert.deepEqual(viewerCloses, ['beta', null])

  const previewStorage = new Map<string, string>()
  const previewOrigin = {
    getItem: (key: string) => previewStorage.get(key) ?? null,
    setItem: (key: string, value: string) => void previewStorage.set(key, value),
  }
  const bus3 = createQueuedBus()
  const firstWin = createRequestTabStore('repo-e', { storage: previewOrigin, channel: bus3.connect(), storageEvents: null })
  const secondWin = createRequestTabStore('repo-e', { storage: previewOrigin, channel: bus3.connect(), storageEvents: null })
  t.after(() => {
    firstWin.dispose()
    secondWin.dispose()
  })
  const evictedRedirects: Array<string | null> = []
  secondWin.onActiveClosed((next) => evictedRedirects.push(next?.id ?? null))
  secondWin.visit('a', location('a'), 'preview')
  bus3.flush()
  firstWin.visit('b', location('b'), 'preview')
  firstWin.close('b')
  secondWin.refresh([])
  bus3.flush()
  assert.deepEqual(evictedRedirects, [])
  assert.deepEqual(tabIds(firstWin), [])
  assert.deepEqual(tabIds(secondWin), [])
  const reloaded = createRequestTabStore('repo-e', { storage: previewOrigin, channel: null, storageEvents: null })
  t.after(() => reloaded.dispose())
  assert.deepEqual(tabIds(reloaded), [])

  const navStorage = new Map<string, string>()
  const navOrigin = {
    getItem: (key: string) => navStorage.get(key) ?? null,
    setItem: (key: string, value: string) => void navStorage.set(key, value),
  }
  const bus4 = createQueuedBus()
  const closer = createRequestTabStore('repo-f', { storage: navOrigin, channel: bus4.connect(), storageEvents: null })
  const navigator = createRequestTabStore('repo-f', { storage: navOrigin, channel: bus4.connect(), storageEvents: null })
  t.after(() => {
    closer.dispose()
    navigator.dispose()
  })
  navigator.visit('a', location('a'), 'pinned')
  navigator.visit('b', location('b'), 'pinned')
  navigator.visit('a', location('a'), 'pinned')
  bus4.flush()
  const navRedirects: Array<string | null> = []
  navigator.onActiveClosed((next) => navRedirects.push(next?.location.pathname ?? null))
  closer.close('a')
  navigator.visit('b', { pathname: '/adam/demo/requests/b/changes', search: {}, hash: '' }, 'preview')
  bus4.flush()
  assert.deepEqual(navRedirects, [])
  assert.equal(navigator.getSnapshot().tabs.find((tab) => tab.id === 'b')?.location.pathname, '/adam/demo/requests/b/changes')
})
