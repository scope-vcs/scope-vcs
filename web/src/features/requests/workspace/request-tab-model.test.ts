import assert from 'node:assert/strict'
import test from 'node:test'
import {
  closeRequestTab,
  emptyRequestTabs,
  parseSharedRequestTabs,
  pinRequestTab,
  receiveRequestTabs,
  requestTabIdFromPath,
  sharedRequestTabs,
  visitRequestTab,
  type RequestTabsState,
} from './request-tab-model'

const discussion = (id: string) => ({ pathname: `/adam/demo/requests/${id}`, search: {}, hash: '' })
const changes = (id: string) => ({
  pathname: `/adam/demo/requests/${id}/changes`,
  search: { file: 'src/main.ts' },
  hash: 'line-12',
})
const summary = (state: RequestTabsState) => ({
  tabs: state.tabs.map((tab) => `${tab.id}${tab.pinned ? '' : '?'}${tab.arrivedFromExternal ? '!' : ''}`),
  activeId: state.activeId,
})

test('a preview tab gives way to the next preview, and a pin waits for its tab to open', () => {
  let state = visitRequestTab(emptyRequestTabs, 'a', discussion('a'), 'preview')
  state = visitRequestTab(state, 'b', discussion('b'), 'preview')
  assert.deepEqual(summary(state), { tabs: ['b?'], activeId: 'b' })

  state = pinRequestTab(state, 'b')
  state = visitRequestTab(state, 'c', discussion('c'), 'preview')
  state = pinRequestTab(state, 'd')
  state = visitRequestTab(state, 'd', discussion('d'), 'preview')
  state = visitRequestTab(state, 'e', discussion('e'), 'arrival')
  assert.deepEqual(summary(state), { tabs: ['b', 'c?', 'd', 'e'], activeId: 'e' })

  state = visitRequestTab(state, 'b', changes('b'), 'preview')
  assert.deepEqual(summary(state), { tabs: ['b', 'c?', 'd', 'e'], activeId: 'b' })
  assert.deepEqual(state.tabs[0]?.location, changes('b'))
  assert.equal(visitRequestTab(state, 'b', changes('b'), 'preview'), state)

  assert.deepEqual(summary(visitRequestTab(state, null, discussion(''), 'preview')), {
    tabs: ['b', 'c?', 'd', 'e'],
    activeId: null,
  })
})

test('closing the active tab hands activation to its right neighbor, then its left, then nothing', () => {
  let state = emptyRequestTabs
  for (const id of ['a', 'b', 'c']) state = visitRequestTab(state, id, discussion(id), 'pinned')
  state = visitRequestTab(state, 'b', discussion('b'), 'preview')

  const middle = closeRequestTab(state, 'b')
  assert.deepEqual([middle.next?.id, middle.closedActive, summary(middle.state)], [
    'c',
    true,
    { tabs: ['a', 'c'], activeId: 'c' },
  ])
  const last = closeRequestTab(middle.state, 'c')
  assert.deepEqual([last.next?.id, summary(last.state)], ['a', { tabs: ['a'], activeId: 'a' }])
  const inactive = closeRequestTab(visitRequestTab(last.state, 'z', discussion('z'), 'pinned'), 'a')
  assert.deepEqual([inactive.closedActive, summary(inactive.state)], [false, { tabs: ['z'], activeId: 'z' }])
  const only = closeRequestTab(inactive.state, 'z')
  assert.deepEqual([only.next, summary(only.state)], [null, { tabs: [], activeId: null }])
})

test('tabs from another window keep this window active tab and mark only what arrived elsewhere', () => {
  let local = visitRequestTab(emptyRequestTabs, 'a', discussion('a'), 'pinned')
  local = visitRequestTab(local, 'b', discussion('b'), 'pinned')
  let remote = visitRequestTab(local, 'c', discussion('c'), 'arrival')

  local = receiveRequestTabs(local, sharedRequestTabs(remote), 'c')
  assert.deepEqual(summary(local), { tabs: ['a', 'b', 'c!'], activeId: 'b' })

  remote = visitRequestTab(remote, 'a', changes('a'), 'preview')
  local = receiveRequestTabs(local, sharedRequestTabs(remote), null)
  assert.deepEqual(summary(local), { tabs: ['a', 'b', 'c!'], activeId: 'b' })
  assert.deepEqual(local.tabs[0]?.location, changes('a'))

  local = visitRequestTab(local, 'c', discussion('c'), 'preview')
  assert.deepEqual(summary(local), { tabs: ['a', 'b', 'c'], activeId: 'c' })
  assert.deepEqual(summary(receiveRequestTabs(local, sharedRequestTabs(remote), 'b')), {
    tabs: ['a', 'b!', 'c'],
    activeId: 'c',
  })
  assert.deepEqual(summary(receiveRequestTabs(local, sharedRequestTabs(closeRequestTab(remote, 'c').state), null)), {
    tabs: ['a', 'b'],
    activeId: null,
  })
})

test('stored tabs keep only well-formed, unique entries', () => {
  const valid = sharedRequestTabs(visitRequestTab(emptyRequestTabs, 'a', changes('a'), 'pinned'))
  assert.deepEqual(
    parseSharedRequestTabs([
      ...valid,
      ...valid,
      { ...valid[0], id: 'b', stateMark: 'exploded' },
      { ...valid[0], id: 'c', location: { pathname: '/x', search: [], hash: '' } },
      null,
    ]),
    valid,
  )
  assert.deepEqual(parseSharedRequestTabs({ tabs: valid }), [])
})

test('the request a location shows comes from its own path', () => {
  const requests = '/adam/demo/requests'
  assert.deepEqual(
    [requests, `${requests}/`, `${requests}/a%2Fb`, `${requests}/a/changes`, '/adam/demo/requests-old/a', '/adam/demo/runs/a'].map(
      (pathname) => requestTabIdFromPath(requests, pathname),
    ),
    [null, null, 'a/b', 'a', null, null],
  )
})
