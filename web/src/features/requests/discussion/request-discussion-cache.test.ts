import assert from 'node:assert/strict'
import test from 'node:test'
import {
  consumeFreshRequestDiscussion,
  loadRequestDiscussionState,
  markRequestDiscussionFresh,
  requestDiscussionCacheKey,
  requestDiscussionResource,
  syncRequestDiscussionProjections,
} from './request-discussion-cache'
import { TemporaryFailureError } from '../../../api/temporary-failure'
import { invalidateRepoResources, rereadLostRepoResources } from '../../repo-detail/repo-resource'
import { deferred, discussion } from './request-discussion-test-fixtures'
import type { RequestDiscussionPage } from './request-discussion-types'
import '../../../lib/page-state-test-fixtures'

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

function projectedPage(revision: string, version: number): RequestDiscussionPage {
  return {
    discussions: [discussion('one', 1, {
      anchor: {
        revision_id: 'rev-1',
        revision_position: 1,
        commit_oid: null,
        path: '/app.ts',
        lines: { side: 'new', start_line: 1, end_line: 1 },
        latest: { kind: 'outdated', revision_id: revision },
      },
    })],
    next_cursor: null,
    snapshot_version: version,
  }
}

async function openDiscussion(key: string, version: number) {
  const { epoch } = await requestDiscussionResource.load(key, '', () =>
    loadRequestDiscussionState(async () => projectedPage('rev-a', version)))
  return { epoch, shown: () => requestDiscussionResource.peek(key)?.collection.byId.get('one')?.anchor?.latest?.revision_id }
}

test('line positions loaded before a push are reloaded when the discussion first opens', async () => {
  let loads = 0
  const load = async () => {
    loads += 1
    return projectedPage('rev-b', 2)
  }
  const current = await openDiscussion('current', 2)
  await syncRequestDiscussionProjections('current', current.epoch, { activityVersion: 2, push: 'a' }, load)
  assert.equal(loads, 0, 'a page as new as the request needs no second load')

  const stale = await openDiscussion('stale', 1)
  await syncRequestDiscussionProjections('stale', stale.epoch, { activityVersion: 2, push: 'b' }, load)
  assert.equal(stale.shown(), 'rev-b')
})

test('a slower reload for an earlier push cannot replace the positions of the latest push', async () => {
  const { epoch, shown } = await openDiscussion('returned', 1)
  await syncRequestDiscussionProjections('returned', epoch, { activityVersion: 1, push: 'a' }, async () => projectedPage('unused', 1))
  const abandoned = deferred<RequestDiscussionPage>()
  const toB = syncRequestDiscussionProjections('returned', epoch, { activityVersion: 2, push: 'b' }, () => abandoned.promise)
  await syncRequestDiscussionProjections('returned', epoch, { activityVersion: 3, push: 'a' }, async () => projectedPage('rev-c', 3))
  abandoned.resolve(projectedPage('rev-b', 2))
  await toB
  assert.equal(shown(), 'rev-c')
})

test('a lost discussion is read again with the rest of its repository', async () => {
  const key = requestDiscussionCacheKey({ repoId: 'lost\0scope', requestId: 'request', viewerId: 'viewer' })
  await requestDiscussionResource.ensure(key, '', () => loadRequestDiscussionState(async () => { throw new TemporaryFailureError() }))
  rereadLostRepoResources('other\0scope')
  assert.equal(requestDiscussionResource.getSnapshot(key).stale, false)
  rereadLostRepoResources('lost\0scope')
  const recovered = await requestDiscussionResource.ensure(key, '', () => loadRequestDiscussionState(async () => page))
  assert.deepEqual(recovered?.collection.order, ['one'])
})
