import assert from 'node:assert/strict'
import test from 'node:test'
import type { RequestBacklogItemResponse, RequestQueueItemResponse } from '../../../api/types.generated'
import { groupReviews, reviewPage, stackMembers } from './request-review-model'

function item(id: string, author: string, draft = false) {
  return {
    request: { id, author_user_id: author, state: draft ? 'Draft' : 'Open' },
    attention: { group: 'waiting', reason: author === 'me' ? 'authored' : 'invited' },
  } as RequestQueueItemResponse
}

function pages(requests: RequestQueueItemResponse[]) {
  const empty = { requests: [], next_cursor: null, next_attention_at_unix: null }
  return { active: { ...empty, requests }, done: empty, unclaimed: empty, set_aside: empty }
}

test('a contributor never sees an invited draft classified as their own', () => {
  const queue = pages([item('my draft', 'me', true), item('invitation', 'another', true), item('submitted', 'me')])
  const groups = groupReviews(queue, [], false)
  assert.deepEqual(groups.get('drafts')?.map(row => row.request.id), ['my draft'])
  assert.deepEqual(groups.get('mine')?.map(row => row.request.id), ['submitted'])
  assert.equal(groups.get('needs_you')?.[0]?.request.id, 'invitation')
})

test('a linked request on the next page keeps its actionable queue row when the same ask arrives in the backlog', () => {
  const items = ['a', 'b', 'c', 'd', 'target'].map(id => item(id, 'me'))
  const groups = groupReviews(pages(items), [{ id: 'target' } as RequestBacklogItemResponse], false)
  assert.equal(groups.has('asks'), false)
  const selection = reviewPage(groups.get('mine') ?? [], 0, 'target')
  assert.equal(selection.visible[0]?.item, items[4])
})

test('stack cues cross queue groups without exposing an unavailable dependency', () => {
  const root = item('start', 'me')
  const child = item('next', 'another')
  const hidden = item('isolated', 'another')
  child.request.stack_parent = { kind: 'available', request: { ...root.request, stack_status: 'waiting_for_parent', stack_depth: 1, head_oid: 'head', current_revision_id: null } }
  hidden.request.stack_parent = { kind: 'unavailable' }
  const queue = pages([root, child, hidden, item('unrelated', 'me')])
  assert.deepEqual(stackMembers(groupReviews(queue, [], false)), new Set(['start', 'next', 'isolated']))
})
