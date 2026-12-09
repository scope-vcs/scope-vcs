import assert from 'node:assert/strict'
import test from 'node:test'
import type { RequestQueueItemResponse } from '../../../api/types.generated'
import { refreshRequestQueue, requestQueueResource, type LoadRequestQueuePage } from './request-queue-cache'

test('an unchanged refresh keeps the cached queue, and a partial change keeps unchanged rows', async () => {
  requestQueueResource.clear()
  const detailed = (id: string, title: string) => ({ request: { id, title } }) as RequestQueueItemResponse
  let titles = { 'active-a': 'A', 'active-b': 'B' }
  const fetchPage: LoadRequestQueuePage = async (section) => ({
    requests: section === 'active' ? Object.entries(titles).map(([id, title]) => detailed(id, title)) : [],
    next_cursor: null,
    next_attention_at_unix: null,
  })
  const open = (version: string) => requestQueueResource.load(
    'shared',
    version,
    (signal) => refreshRequestQueue('shared', fetchPage, signal),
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
