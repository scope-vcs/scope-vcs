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

test('closing a tab records a tombstone that survives delayed snapshots and late metadata refreshes', () => {
  let opened = visitRequestTab(emptyRequestTabs, 'a', discussion('a'), 'pinned', 10)
  opened = visitRequestTab(opened, 'b', discussion('b'), 'pinned', 20)
  const closed = closeRequestTab(opened, 'b', 30)
  assert.equal(closed.closedActive, true)
  assert.equal(closed.next?.id, 'a')

  const staleRefreshed = refreshRequestTabs(
    opened,
    [{ id: 'b', title: 'Late metadata', handle: '#9', stateMark: 'ready' }],
    { now: 40 },
  )
  assert.deepEqual(summary(mergeSharedRequestTabs(closed.state, sharedRequestTabsSnapshot(staleRefreshed), null).state), {
    tabs: ['a'],
    activeId: 'a',
  })
  const remoteClose = mergeSharedRequestTabs(staleRefreshed, sharedRequestTabsSnapshot(closed.state), null)
  assert.equal(remoteClose.closedActive, true)
  assert.equal(remoteClose.nextAfterClose?.id, 'a')
  assert.deepEqual(summary(remoteClose.state), { tabs: ['a'], activeId: 'a' })

  const reopened = visitRequestTab(closed.state, 'b', discussion('b'), 'pinned', 50)
  assert.deepEqual(summary(mergeSharedRequestTabs(closed.state, sharedRequestTabsSnapshot(reopened), 'b').state), {
    tabs: ['a', 'b!'],
    activeId: 'a',
  })
})

test('merging snapshots preserves concurrent opens, views, pins, preview evictions, and canonical search equality', () => {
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
    { pathname: '/adam/demo/requests/x/changes', search: { a: '1', b: '2' }, hash: '' },
    'pinned',
    200,
  )
  const sameMsB = visitRequestTab(
    visitRequestTab(emptyRequestTabs, 'x', discussion('x'), 'pinned', 10),
    'x',
    { pathname: '/adam/demo/requests/x/changes', search: { b: '2', a: '1' }, hash: '' },
    'pinned',
    200,
  )
  const resolvedA = mergeSharedRequestTabs(sameMsA, sharedRequestTabsSnapshot(sameMsB), null)
  const resolvedB = mergeSharedRequestTabs(sameMsB, sharedRequestTabsSnapshot(sameMsA), null)
  assert.equal(resolvedA.needsRepublish, false)
  assert.equal(resolvedB.needsRepublish, false)

  const common = refreshRequestTabs(
    visitRequestTab(emptyRequestTabs, 'v', discussion('v'), 'pinned', 10),
    [{ id: 'v', title: 'Old title', handle: '#7', stateMark: 'idle' }],
    { now: 15 },
  )
  const navigated = visitRequestTab(common, 'v', changes('v'), 'pinned', 20)
  const refreshed = refreshRequestTabs(
    common,
    [{ id: 'v', title: 'New title', handle: '#7', stateMark: 'ready' }],
    { now: 30 },
  )
  const mergedNav = mergeSharedRequestTabs(navigated, sharedRequestTabsSnapshot(refreshed), null)
  const mergedRef = mergeSharedRequestTabs(refreshed, sharedRequestTabsSnapshot(navigated), null)
  assert.deepEqual(mergedNav.state.tabs[0]?.location, changes('v'))
  assert.equal(mergedNav.state.tabs[0].title, 'New title')
  assert.equal(mergedNav.state.tabs[0].stateMark, 'ready')
  assert.deepEqual(sharedRequestTabsSnapshot(mergedNav.state), sharedRequestTabsSnapshot(mergedRef.state))

  const previewBase = visitRequestTab(emptyRequestTabs, 'p', discussion('p'), 'preview', 10)
  const pinnedWin = pinRequestTab(previewBase, 'p')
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

  const previewA = visitRequestTab(emptyRequestTabs, 'pa', discussion('pa'), 'preview', 10)
  const previewB = visitRequestTab(previewA, 'pb', discussion('pb'), 'preview', 20)
  const previewARefreshed = refreshRequestTabs(
    previewA,
    [{ id: 'pa', title: 'Stale A', handle: '#1', stateMark: 'ready' }],
    { now: 30 },
  )
  const previewEvicted = mergeSharedRequestTabs(previewARefreshed, sharedRequestTabsSnapshot(previewB), null)
  assert.equal(previewEvicted.closedActive, false)
  assert.equal(previewEvicted.nextAfterClose, null)
  assert.deepEqual(summary(previewEvicted.state), { tabs: ['pb?'], activeId: null })
  assert.deepEqual(summary(mergeSharedRequestTabs(previewB, sharedRequestTabsSnapshot(previewARefreshed), null).state), {
    tabs: ['pb?'],
    activeId: 'pb',
  })

  const closedPreviewB = closeRequestTab(previewB, 'pb', 30).state
  const staleAfterClose = mergeSharedRequestTabs(previewA, sharedRequestTabsSnapshot(closedPreviewB), null)
  assert.equal(staleAfterClose.closedActive, false)
  assert.deepEqual(summary(staleAfterClose.state), { tabs: [], activeId: null })
})

test('an unavailable request rejects local visits and remote snapshots, while detail metadata survives pre-visit refresh', () => {
  let state = markRequestTabUnavailable(emptyRequestTabs, 'gone', 10)
  state = visitRequestTab(state, 'gone', discussion('gone'), 'preview', 20)
  assert.deepEqual(summary(state), { tabs: [], activeId: null })

  const remoteWithGone = visitRequestTab(emptyRequestTabs, 'gone', discussion('gone'), 'pinned', 25)
  const mergedBlocked = mergeSharedRequestTabs(state, sharedRequestTabsSnapshot(remoteWithGone), null)
  assert.deepEqual(summary(mergedBlocked.state), { tabs: [], activeId: null })
  assert.equal(mergedBlocked.needsRepublish, true)
  assert.deepEqual(
    summary(mergeSharedRequestTabs(remoteWithGone, sharedRequestTabsSnapshot(mergedBlocked.state), null).state),
    { tabs: [], activeId: null },
  )

  state = refreshRequestTabs(mergedBlocked.state, [{ id: 'gone', title: 'Restored', handle: '#9', stateMark: 'ready' }], {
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
