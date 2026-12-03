import assert from 'node:assert/strict'
import test from 'node:test'
import {
  closeRequestTab,
  emptyRequestTabs,
  markRequestTabUnavailable,
  mergeSharedRequestTabs,
  parseSharedRequestTabs,
  pinRequestTab,
  refreshRequestTabs,
  requestTabIdFromPath,
  sharedRequestTabsSnapshot,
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

test('merging snapshots preserves concurrent opens, marks arrivals, and hands off a remotely closed active tab', () => {
  let local = visitRequestTab(emptyRequestTabs, 'a', discussion('a'), 'pinned', 10)
  local = visitRequestTab(local, 'b', discussion('b'), 'pinned', 20)
  let remote = visitRequestTab(local, 'c', discussion('c'), 'arrival', 30)

  local = mergeSharedRequestTabs(local, sharedRequestTabsSnapshot(remote), 'c').state
  assert.deepEqual(summary(local), { tabs: ['a', 'b', 'c!'], activeId: 'b' })

  remote = visitRequestTab(remote, 'a', changes('a'), 'preview', 40)
  local = mergeSharedRequestTabs(local, sharedRequestTabsSnapshot(remote), null).state
  assert.deepEqual(summary(local), { tabs: ['a', 'b', 'c!'], activeId: 'b' })
  assert.deepEqual(local.tabs[0]?.location, changes('a'))

  local = visitRequestTab(local, 'c', discussion('c'), 'preview', 50)
  assert.deepEqual(summary(local), { tabs: ['a', 'b', 'c'], activeId: 'c' })

  const remoteClosed = closeRequestTab(remote, 'c', 60).state
  const afterClose = mergeSharedRequestTabs(local, sharedRequestTabsSnapshot(remoteClosed), null)
  assert.equal(afterClose.closedActive, true)
  assert.equal(afterClose.nextAfterClose?.id, 'b')
  assert.deepEqual(summary(afterClose.state), { tabs: ['a', 'b'], activeId: 'b' })

  const left = visitRequestTab(emptyRequestTabs, 'one', discussion('one'), 'pinned', 100)
  const right = visitRequestTab(emptyRequestTabs, 'two', discussion('two'), 'pinned', 101)
  const mergedLeft = mergeSharedRequestTabs(left, sharedRequestTabsSnapshot(right), 'two')
  const mergedRight = mergeSharedRequestTabs(right, sharedRequestTabsSnapshot(left), 'one')
  assert.deepEqual(summary(mergedLeft.state), { tabs: ['one', 'two!'], activeId: 'one' })
  assert.deepEqual(summary(mergedRight.state), { tabs: ['one!', 'two'], activeId: 'two' })
  assert.equal(mergedLeft.needsRepublish, true)
  assert.equal(mergedRight.needsRepublish, true)
  assert.equal(
    mergeSharedRequestTabs(mergedLeft.state, sharedRequestTabsSnapshot(mergedRight.state), null).needsRepublish,
    false,
  )

  const sameMsA = visitRequestTab(
    visitRequestTab(emptyRequestTabs, 'x', discussion('x'), 'pinned', 10),
    'x',
    changes('x'),
    'pinned',
    200,
  )
  const sameMsB = visitRequestTab(
    visitRequestTab(emptyRequestTabs, 'x', discussion('x'), 'pinned', 10),
    'x',
    { pathname: '/adam/demo/requests/x/changes', search: { file: 'src/other.ts' }, hash: '' },
    'pinned',
    200,
  )
  const resolvedA = mergeSharedRequestTabs(sameMsA, sharedRequestTabsSnapshot(sameMsB), null)
  const resolvedB = mergeSharedRequestTabs(sameMsB, sharedRequestTabsSnapshot(sameMsA), null)
  assert.deepEqual(sharedRequestTabsSnapshot(resolvedA.state), sharedRequestTabsSnapshot(resolvedB.state))
  assert.equal(
    mergeSharedRequestTabs(resolvedA.state, sharedRequestTabsSnapshot(resolvedB.state), null).needsRepublish,
    false,
  )

  const previewBase = visitRequestTab(emptyRequestTabs, 'p', discussion('p'), 'preview', 10)
  const pinnedWin = pinRequestTab(previewBase, 'p', 20)
  const metadataWin = refreshRequestTabs(
    previewBase,
    [{ id: 'p', title: 'Fresh title', handle: '#7', stateMark: 'ready' }],
    { now: 30 },
  )
  const mergedPin = mergeSharedRequestTabs(pinnedWin, sharedRequestTabsSnapshot(metadataWin), null)
  const mergedMeta = mergeSharedRequestTabs(metadataWin, sharedRequestTabsSnapshot(pinnedWin), null)
  assert.equal(mergedPin.state.tabs[0]?.pinned, true)
  assert.equal(mergedPin.state.tabs[0].title, 'Fresh title')
  assert.deepEqual(sharedRequestTabsSnapshot(mergedPin.state), sharedRequestTabsSnapshot(mergedMeta.state))
  assert.equal(
    mergeSharedRequestTabs(mergedPin.state, sharedRequestTabsSnapshot(mergedMeta.state), null).needsRepublish,
    false,
  )

  const opened = visitRequestTab(emptyRequestTabs, 'z', discussion('z'), 'pinned', 10)
  const closed = closeRequestTab(opened, 'z', 20).state
  const staleRefreshed = refreshRequestTabs(
    opened,
    [{ id: 'z', title: 'Late metadata', handle: '#9', stateMark: 'ready' }],
    { now: 30 },
  )
  assert.deepEqual(summary(mergeSharedRequestTabs(closed, sharedRequestTabsSnapshot(staleRefreshed), null).state), {
    tabs: [],
    activeId: null,
  })
  assert.deepEqual(summary(mergeSharedRequestTabs(staleRefreshed, sharedRequestTabsSnapshot(closed), null).state), {
    tabs: [],
    activeId: null,
  })
  const reopened = visitRequestTab(closed, 'z', discussion('z'), 'pinned', 40)
  assert.deepEqual(summary(mergeSharedRequestTabs(closed, sharedRequestTabsSnapshot(reopened), 'z').state), {
    tabs: ['z!'],
    activeId: null,
  })

  const previewA = visitRequestTab(emptyRequestTabs, 'pa', discussion('pa'), 'preview', 10)
  const previewB = visitRequestTab(previewA, 'pb', discussion('pb'), 'preview', 20)
  const previewARefreshed = refreshRequestTabs(
    previewA,
    [{ id: 'pa', title: 'Stale A', handle: '#1', stateMark: 'ready' }],
    { now: 30 },
  )
  assert.deepEqual(summary(mergeSharedRequestTabs(previewB, sharedRequestTabsSnapshot(previewARefreshed), null).state), {
    tabs: ['pb?'],
    activeId: 'pb',
  })
  assert.deepEqual(summary(mergeSharedRequestTabs(previewARefreshed, sharedRequestTabsSnapshot(previewB), null).state), {
    tabs: ['pb?'],
    activeId: 'pb',
  })
})

test('an unavailable request cannot be recreated by route registration and detail metadata survives pre-visit refresh', () => {
  let state = markRequestTabUnavailable(emptyRequestTabs, 'gone', 10)
  state = visitRequestTab(state, 'gone', discussion('gone'), 'preview', 20)
  assert.deepEqual(summary(state), { tabs: [], activeId: null })

  state = refreshRequestTabs(state, [{ id: 'gone', title: 'Restored', handle: '#9', stateMark: 'ready' }], {
    rememberMissing: true,
    now: 30,
  })
  state = visitRequestTab(state, 'gone', discussion('gone'), 'preview', 40)
  assert.deepEqual(summary(state), { tabs: ['gone?'], activeId: 'gone' })
  assert.equal(state.tabs[0]?.title, 'Restored')
  assert.equal(state.tabs[0].stateMark, 'ready')

  state = refreshRequestTabs(state, [{ id: 'gone', title: 'Remote title', handle: '#9', stateMark: 'ready' }], {
    now: 50,
  })
  assert.equal(state.tabs[0]?.title, 'Remote title')
  const untouched = refreshRequestTabs(
    state,
    [{ id: 'gone', title: 'Stale local title', handle: '#9', stateMark: 'idle' }],
    { fillMissingOnly: true, now: 60 },
  )
  assert.equal(untouched, state)
})

test('stored tabs keep only well-formed, unique entries', () => {
  const valid = sharedRequestTabsSnapshot(visitRequestTab(emptyRequestTabs, 'a', changes('a'), 'pinned', 10)).tabs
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
