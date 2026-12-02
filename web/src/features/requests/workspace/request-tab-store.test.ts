import assert from 'node:assert/strict'
import test from 'node:test'
import { createRequestTabStore, type RequestTabStore } from './request-tab-store'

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
