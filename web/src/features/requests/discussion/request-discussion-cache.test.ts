import assert from 'node:assert/strict'
import test from 'node:test'
import {
  consumeFreshRequestDiscussion,
  loadRequestDiscussionState,
  markRequestDiscussionFresh,
} from './request-discussion-cache'
import { invalidateRepoResources } from '../../repo-detail/repo-resource'
import { discussion } from './request-discussion-test-fixtures'

const page = { discussions: [discussion('one', 1)], next_cursor: 'older', snapshot_version: 1 }

test('a freshly loaded discussion skips its first catch-up exactly once', async () => {
  const state = await loadRequestDiscussionState(async () => page, () => 1_000)
  assert.equal(consumeFreshRequestDiscussion(state.epoch, 1_500), true)
  assert.equal(consumeFreshRequestDiscussion(state.epoch, 1_500), false, 'a remount of the retained view catches up')
})

test('a discussion is not fresh once its load is old or a timeline change arrived', async () => {
  const old = await loadRequestDiscussionState(async () => page, () => 1_000)
  assert.equal(consumeFreshRequestDiscussion(old.epoch, 11_000), false)

  const raced = await loadRequestDiscussionState(async () => {
    invalidateRepoResources('scope', [{ topic: 'requestTimeline', requestId: 'request-1' }])
    return page
  }, () => 1_000)
  assert.equal(consumeFreshRequestDiscussion(raced.epoch, 1_000), false, 'a change during the load is caught up')

  const lagged = await loadRequestDiscussionState(async () => page, () => 1_000)
  invalidateRepoResources('scope', [{ topic: 'requestTimeline' }])
  assert.equal(consumeFreshRequestDiscussion(lagged.epoch, 1_000), false, 'a change before mount is caught up')

  const unrelated = await loadRequestDiscussionState(async () => page, () => 1_000)
  invalidateRepoResources('scope', [{ topic: 'summary' }])
  assert.equal(consumeFreshRequestDiscussion(unrelated.epoch, 1_000), true)
})

test('a view that unmounts caught up skips catch-up on a quick remount until the timeline changes', async () => {
  const state = await loadRequestDiscussionState(async () => page, () => 1_000)
  assert.equal(consumeFreshRequestDiscussion(state.epoch, 1_000), true)
  markRequestDiscussionFresh(state.epoch, 2_000)
  assert.equal(consumeFreshRequestDiscussion(state.epoch, 3_000), true)
  markRequestDiscussionFresh(state.epoch, 3_000)
  invalidateRepoResources('scope', [{ topic: 'requestDiscussion', requestId: 'request-1' }])
  assert.equal(consumeFreshRequestDiscussion(state.epoch, 3_500), false, 'activity while unmounted is caught up')
})
