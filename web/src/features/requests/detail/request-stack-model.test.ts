import assert from 'node:assert/strict'
import test from 'node:test'
import type { RequestStackNodeResponse } from '@/api/types.generated'
import { deferred } from '../discussion/request-discussion-test-fixtures'
import { afterStackMerge } from './request-stack-model'

const next: RequestStackNodeResponse = {
  id: 'next', handle: 'next', title: 'Follow-up', state: 'Open', stack_status: 'waiting_for_parent',
  stack_depth: 2, head_oid: 'head', current_revision_id: 'revision',
}
const children = { requests: [next], next_cursor: null }

test('a partial page never sends the reviewer to the first visible request', async () => {
  const page = { ...children, next_cursor: 'more' }
  const choices = await afterStackMerge(page, () => true, () => assert.fail('should not pick a request'))
  assert.equal(choices?.next, undefined)
  assert.deepEqual(choices?.open, [next])
})

test('a draft or closed sibling does not hide the only open follow-up, which must still be open after merge', async () => {
  const page = { ...children, requests: [
    { ...next, id: 'closed', state: 'Closed' as const },
    { ...next, id: 'draft', state: 'Draft' as const },
    next,
  ] }
  const result = await afterStackMerge(page, () => true, async (id) => ({ id, state: 'Open' }))
  assert.equal(result?.next?.id, next.id)
  const closed = await afterStackMerge(page, () => true, async (id) => ({ id, state: 'Closed' }))
  assert.equal(closed, null)
})

test('leaving while the next request loads cancels the automatic navigation', async () => {
  const loaded = deferred<RequestStackNodeResponse>()
  let selected = true
  const pending = afterStackMerge(children, () => selected, () => loaded.promise)
  selected = false
  loaded.resolve(next)
  assert.equal(await pending, null)
})
