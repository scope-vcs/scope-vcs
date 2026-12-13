import assert from 'node:assert/strict'
import test from 'node:test'
import type { RequestDetailResponse } from '../../../api/types.generated'
import type { RequestQueuePages } from './request-list-model'
import { reviewStack } from './review-stack'

function entry(id: string, parent?: string) {
  return { request: {
    id, title: id, change: { head_oid: 'old' }, mergeability: { status: 'ChecksFailed' },
    stack_parent: parent ? { kind: 'available', request: { id: parent } } : null,
  } }
}

const pages = {
  active: { requests: [entry('tip', 'left'), entry('fork', 'old-parent'), entry('old-parent')] },
  unclaimed: { requests: [entry('right', 'fork'), entry('left', 'fork')] },
  set_aside: { requests: [] },
  done: { requests: [] },
} as unknown as RequestQueuePages

function selected(hidden: boolean) {
  return {
    request: entry('fork').request,
    stack_navigation: {
      ancestors: hidden ? [] : [{ id: 'root', head_oid: 'root-head' }],
      ancestors_unavailable: hidden,
      children: { requests: [{ id: 'left', title: 'updated', head_oid: 'new' }, { id: 'right', head_oid: 'old' }] },
    },
  } as unknown as RequestDetailResponse
}

test('the current stack replaces older queue relationships and keeps loaded forks and descendants', () => {
  const rows = reviewStack(selected(false), pages)
  assert.deepEqual(rows.map(({ node, placement }) => [node.id, placement.depth]), [
    ['root', 0], ['fork', 1], ['left', 2], ['tip', 3], ['right', 2],
  ])
  assert.equal(rows[2]?.node.title, 'updated')
  assert.equal(rows[2].node.mergeability, undefined)
  assert.equal(rows[4]?.node.mergeability?.status, 'ChecksFailed')
})

test('a hidden parent is never recovered from the queue', () => {
  const rows = reviewStack(selected(true), pages)
  assert.equal(rows[0]?.node.id, 'fork')
  assert.equal(rows[0].placement.elbow, 'elsewhere')
  assert.equal(rows.some(({ node }) => node.id === 'old-parent'), false)
})
