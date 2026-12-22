import assert from 'node:assert/strict'
import test from 'node:test'
import { discussion, discussionPage } from './request-discussion-test-fixtures'
import {
  appendDiscussionPage,
  applyDiscussionChanges,
  collectionFromPage,
  includeFocusedDiscussion,
  insertOptimisticDiscussion,
  markDiscussionRead,
  mergeDiscussion,
  mergeRefreshedDiscussionPage,
  restoreDiscussionUnread,
} from './request-discussion-model'

test('includes an explicitly focused discussion beyond the first page', () => {
  const result = includeFocusedDiscussion(
    discussionPage([discussion('newest', 10)], 10, 'older'),
    discussionPage([discussion('focused', 2)], 10),
  )
  assert.deepEqual(result?.discussions.map(({ id }) => id), ['newest', 'focused'])
  assert.equal(result.next_cursor, 'older')
})

test('appends cursor pages without duplicating discussions', () => {
  const first = collectionFromPage(discussionPage([discussion('one', 5), discussion('two', 4)], 5, 'next'))
  const result = appendDiscussionPage(first, discussionPage([discussion('two', 4), discussion('three', 3)], 5))
  assert.deepEqual(result.order, ['three', 'two', 'one'])
  assert.equal(result.nextCursor, null)
})

test('pagination cannot replace a newer discussion projection', () => {
  const base = collectionFromPage(discussionPage([discussion('one', 12)], 12, 'older'))
  const current = mergeDiscussion(base, {
    ...discussion('one', 12),
    expanded: true,
  })
  const paged = appendDiscussionPage(current, discussionPage([discussion('one', 7), discussion('older', 6)], 7))

  assert.equal(paged.byId.get('one')?.last_activity_position, 12)
  assert.equal(paged.byId.get('one')?.expanded, true)
  assert.equal(paged.snapshotVersion, 12)
  assert.equal(paged.nextCursor, null)
  assert.deepEqual(paged.order, ['older', 'one'])
})

test('realtime patches a discussion without moving it under the cursor', () => {
  const collection = collectionFromPage(discussionPage([discussion('one', 5), discussion('two', 4)], 5))
  const patched = applyDiscussionChanges(
    collection,
    [discussion('two', 9)],
    9,
  )
  assert.deepEqual(patched.order, ['two', 'one'])
})

test('catch-up replaces an optimistic discussion by its client id', () => {
  const collection = collectionFromPage(discussionPage([], 5))
  const pending = insertOptimisticDiscussion(collection, {
    ...discussion('client-1', Number.MAX_SAFE_INTEGER),
    pending: 'sending',
  })
  const accepted = applyDiscussionChanges(
    pending,
    [{ ...discussion('server-1', 6), client_discussion_id: 'client-1' }],
    6,
  )

  assert.equal(accepted.byId.has('client-1'), false)
  assert.equal(accepted.byId.get('server-1')?.pending, undefined)
  assert.deepEqual(accepted.order, ['server-1'])
  assert.equal(accepted.snapshotVersion, 6)
})

test('mutation responses do not advance the authoritative catch-up cursor', () => {
  const collection = collectionFromPage(discussionPage([discussion('one', 5)], 5))
  const patched = mergeDiscussion(collection, discussion('one', 9))
  assert.equal(patched.snapshotVersion, 5)
  assert.equal(patched.byId.get('one')?.last_activity_position, 9)
})


test('a load answered before a discussion was read cannot mark it unread again', () => {
  const unread = discussion('one', 5, { read_through_position: 4, unread_count: 1 })
  const beforeRead = discussionPage([unread], 5)
  const read = markDiscussionRead(collectionFromPage(beforeRead), 'one')
  assert.equal(mergeRefreshedDiscussionPage(read, beforeRead).byId.get('one')?.unread_count, 0)

  const replied = discussion('one', 6, { read_through_position: 5, unread_count: 1 })
  assert.equal(mergeDiscussion(read, replied).byId.get('one')?.unread_count, 1, 'new activity is still unread')

  const restored = restoreDiscussionUnread(read, unread)
  assert.equal(restored.byId.get('one')?.unread_count, 1, 'a read the server refused is undone')
  assert.equal(markDiscussionRead(restored, 'one').byId.get('one')?.unread_count, 0)
})
