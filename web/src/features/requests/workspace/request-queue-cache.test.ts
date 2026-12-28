import assert from 'node:assert/strict'
import test from 'node:test'
import type {
  RequestQueueBootstrapResponse,
  RequestQueueItemResponse,
  RequestQueuePageResponse,
  RequestQueueSection,
} from '../../../api/types.generated'
import { applyAttentionMoves } from './request-attention-moves'
import { requestQueueSelectionId } from './request-list-model'
import { refreshRequestQueue, requestQueueResource, type RequestQueueLoaders } from './request-queue-cache'
import { requestStatusLabel } from './request-workspace-model'
import '../../../lib/page-state-test-fixtures'

function item(id: string) {
  return { request: { id }, approach_ids: [], open_approaches: 0, attention_at_unix: 1, attention: { revision: 1 } } as unknown as RequestQueueItemResponse
}

function page(ids: string[], nextCursor: string | null = null): RequestQueuePageResponse {
  return { next_attention_at_unix: null, next_cursor: nextCursor, requests: ids.map(item) }
}

test('opening any approach selects the same row and only open approaches count toward comparison', () => {
  const decision = { ...item('a'), next_step: 'review' as const, approach_ids: ['a', 'b', 'c'], open_approaches: 2 }
  const active = { ...page([]), requests: [decision] }
  const pages = { active, unclaimed: page(['other']), set_aside: page([]), done: page([]) }
  assert.equal(requestStatusLabel(decision, true), 'Compare 2 approaches')
  assert.equal(requestStatusLabel({ ...decision, next_step: 'wait' }, true), '2 approaches')
  for (const id of decision.approach_ids) assert.equal(requestQueueSelectionId(pages, id), 'a')
  assert.equal(requestQueueSelectionId(pages, 'other'), 'other')
  assert.equal(requestQueueSelectionId({ ...pages, active: page(['b']) }, 'b'), 'b')
})

test('an unchanged refresh keeps the cached queue, and a partial change keeps unchanged rows', async () => {
  requestQueueResource.clear()
  const detailed = (id: string, title: string) => ({ request: { id, title } }) as RequestQueueItemResponse
  let titles = { 'active-a': 'A', 'active-b': 'B' }
  const loaders: RequestQueueLoaders = {
    bootstrap: async () => ({
      active: {
        requests: Object.entries(titles).map(([id, title]) => detailed(id, title)),
        next_cursor: null,
        next_attention_at_unix: null,
      },
      done: page([]),
      set_aside: page([]),
      unclaimed: page([]),
    }),
    page: async () => page([]),
  }
  const open = (version: string) => requestQueueResource.load(
    'shared',
    version,
    (signal) => refreshRequestQueue('shared', loaders, signal),
  )
  const first = await open('1')
  requestQueueResource.invalidate('shared')
  assert.equal(await open('2'), first, 'a lagged refresh with equal rows keeps every reference')

  titles = { 'active-a': 'A', 'active-b': 'Bee' }
  requestQueueResource.invalidate('shared')
  const changed = await open('3')
  assert.notEqual(changed, first)
  assert.equal(changed.pages.active.requests[0], first.pages.active.requests[0])
  assert.notEqual(changed.pages.active.requests[1], first.pages.active.requests[1])
  assert.equal(changed.pages.done, first.pages.done)
})

test('queue refresh loads all four sections with one bootstrap call and uses page loader only for deeper cursors', async () => {
  let bootstraps = 0
  const pageCalls: Array<{ cursor: string | null; section: RequestQueueSection }> = []
  const bootstrapResponse: RequestQueueBootstrapResponse = {
    active: page(['req_active']),
    done: page([]),
    set_aside: page([]),
    unclaimed: page(['req_1'], 'cursor_2'),
  }
  const loaders: RequestQueueLoaders = {
    bootstrap: async () => {
      bootstraps += 1
      return bootstrapResponse
    },
    page: async (section, cursor) => {
      pageCalls.push({ cursor, section })
      return page(['req_2'])
    },
  }
  const state = await refreshRequestQueue(null, loaders, new AbortController().signal)
  assert.equal(bootstraps, 1)
  assert.deepEqual(pageCalls, [])
  assert.deepEqual(state.pages.active.requests.map((row) => row.request.id), ['req_active'])
  assert.deepEqual(state.pages.unclaimed.requests.map((row) => row.request.id), ['req_1'])
})

test('attention moves affect matching search rows only, even while a refresh is behind', () => {
  const results = { active: page(['match']), unclaimed: page([]), done: page([]), set_aside: page([]) }
  const move = { item: item('match'), atUnix: 12, command: { action: 'settle' }, confirmed: null } as const
  const other = { ...move, item: item('not-in-search') }
  assert.equal(applyAttentionMoves(results, [other]), results)
  const hidden = applyAttentionMoves(results, [move, other])
  assert.deepEqual(hidden.active.requests, [])
  assert.deepEqual(hidden.set_aside.requests.map(row => row.request.id), ['match'])
  const snoozed = applyAttentionMoves(results, [{ ...move, command: { action: 'snooze', until_unix: 100 } }])
  assert.equal(snoozed.set_aside.requests[0]?.attention.reason, 'snoozed')
  const restored = applyAttentionMoves(hidden, [{ ...move, command: { action: 'restore' } }])
  assert.equal(restored.active.requests[0]?.attention.reason, 'restored')
  assert.deepEqual(restored.set_aside.requests, [])

  const settled = hidden.set_aside.requests[0]
  assert.ok(settled)
  const confirmed = { ...move, confirmed: { attention: { ...settled.attention, revision: 2 }, claimer: null, next_step: 'wait' } } as const
  const caughtUp = applyAttentionMoves(results, [confirmed])
  assert.equal(applyAttentionMoves(caughtUp, [confirmed]), caughtUp)
  assert.equal(caughtUp.set_aside.requests[0]?.attention.revision, 2)
})
