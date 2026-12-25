import assert from 'node:assert/strict'
import test from 'node:test'
import type { RequestBacklogItemResponse, RequestBacklogPageResponse } from '../../../api/types.generated'
import { refreshRequestBacklog, requestBacklogResource, type LoadRequestBacklogPage } from './request-backlog-resource'
import '../../../lib/page-state-test-fixtures'

const item = (id: string, title: string) => ({ id, title }) as RequestBacklogItemResponse

test('an unchanged backlog refresh keeps the cached page, and a partial change keeps unchanged asks', async () => {
  requestBacklogResource.clear()
  let titles = ['First', 'Second']
  const load: LoadRequestBacklogPage = async (): Promise<RequestBacklogPageResponse> => ({
    requests: titles.map((title, index) => item(`ask-${index}`, title)),
    next_cursor: null,
    total: titles.length,
  })
  const open = (version: string) => requestBacklogResource.load('asks', version, (signal) => refreshRequestBacklog('asks', load, signal))
  const first = await open('1')
  requestBacklogResource.invalidate('asks')
  assert.equal(await open('2'), first)

  titles = ['First', 'Changed']
  requestBacklogResource.invalidate('asks')
  const changed = await open('3')
  assert.notEqual(changed, first)
  assert.equal(changed.requests[0], first.requests[0])
  assert.deepEqual(changed.requests[1], item('ask-1', 'Changed'))
})
