import assert from 'node:assert/strict'
import test from 'node:test'
import type {
  RequestQueueBootstrapResponse,
  RequestQueueItemResponse,
  RequestQueuePageResponse,
  RequestQueueSection,
} from '../../../api/types.generated'
import { refreshRequestQueue, type RequestQueueLoaders } from './request-queue-cache'

function item(id: string) {
  return { request: { id }, attention: { revision: 1 } } as unknown as RequestQueueItemResponse
}

function page(ids: string[], nextCursor: string | null = null): RequestQueuePageResponse {
  return { next_attention_at_unix: null, next_cursor: nextCursor, requests: ids.map(item) }
}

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
