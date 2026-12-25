import assert from 'node:assert/strict'
import test, { mock } from 'node:test'
import type { RequestRevisionListResponse } from '@/api/types.generated'
import { requestChangesResource, requestChangesSelectionIdentity, retainPinnedRequestChanges, warmRequestChanges } from './request-changes-resource'
import '../../../lib/page-state-test-fixtures'

const revisions = { revisions: [], review_revision_id: null } as unknown as RequestRevisionListResponse
const loadedFor = (viewerId: string | null = 'maya') => ({ revisions, viewerId })
const identityFor = (scope: string) => `${scope}\0request\0revision`

test('a cold open starts revisions before the request route resolves the viewer scope', async () => {
  requestChangesResource.clear()
  let resolveTarget!: (target: { scope: string; viewerId: string | null } | null) => void
  const load = mock.fn(async () => loadedFor('maya'))
  const warmed = warmRequestChanges({
    identityFor,
    knownScope: null,
    load,
    resolveTarget: () => new Promise((resolve) => { resolveTarget = resolve }),
    unchanged: () => true,
  })
  assert.equal(load.mock.callCount(), 1, 'revisions load in parallel with request state')
  resolveTarget({ scope: 'scope', viewerId: 'maya' })
  await warmed
  assert.equal(await requestChangesResource.ensure(identityFor('scope'), '', () => load().then((loaded) => loaded.revisions)), revisions)
  assert.equal(load.mock.callCount(), 1, 'the view reuses the started load')
})

test('a viewer mismatch or repository change during cold open reloads instead of reusing the speculative response', async () => {
  requestChangesResource.clear()
  let calls = 0
  const memberRevisions = { revisions: [], review_revision_id: 'rev-member' } as unknown as RequestRevisionListResponse
  const load = mock.fn(async () => {
    calls += 1
    return calls === 1 ? { revisions, viewerId: null } : { revisions: memberRevisions, viewerId: 'maya' }
  })
  await warmRequestChanges({
    identityFor,
    knownScope: null,
    load,
    resolveTarget: async () => ({ scope: 'scope', viewerId: 'maya' }),
    unchanged: () => true,
  })
  const resolved = await requestChangesResource.ensure(identityFor('scope'), '', () => load().then((loaded) => loaded.revisions))
  assert.equal(resolved, memberRevisions)
  assert.equal(load.mock.callCount(), 2)

  requestChangesResource.clear()
  const staleLoad = mock.fn(async () => loadedFor('maya'))
  await warmRequestChanges({
    identityFor,
    knownScope: null,
    load: staleLoad,
    resolveTarget: async () => ({ scope: 'scope', viewerId: 'maya' }),
    unchanged: () => false,
  })
  await requestChangesResource.ensure(identityFor('scope'), '', () => staleLoad().then((loaded) => loaded.revisions))
  assert.equal(staleLoad.mock.callCount(), 2)
})

test('a known scope loads directly, a retained selection loads nothing, and an aborted loader writes nothing', async () => {
  requestChangesResource.clear()
  const load = mock.fn(async () => loadedFor('maya'))
  const resolveTarget = mock.fn(async () => ({ scope: 'scope', viewerId: 'maya' }))
  await warmRequestChanges({ identityFor, knownScope: 'scope', load, resolveTarget, unchanged: () => true })
  await requestChangesResource.ensure(identityFor('scope'), '', () => load().then((loaded) => loaded.revisions))
  assert.equal(load.mock.callCount(), 1)
  await warmRequestChanges({ identityFor, knownScope: 'scope', load, resolveTarget, unchanged: () => true })
  assert.equal(load.mock.callCount(), 1, 'going back to a retained revision issues no request')
  assert.equal(resolveTarget.mock.callCount(), 0)

  requestChangesResource.clear()
  const controller = new AbortController()
  let finishScope!: (target: { scope: string; viewerId: string | null } | null) => void
  const abortedLoad = mock.fn(async () => loadedFor('maya'))
  const pending = warmRequestChanges({
    identityFor,
    knownScope: null,
    load: abortedLoad,
    resolveTarget: () => new Promise((resolve) => { finishScope = resolve }),
    signal: controller.signal,
    unchanged: () => true,
  })
  controller.abort()
  finishScope({ scope: 'scope', viewerId: 'maya' })
  await pending
  assert.equal(requestChangesResource.peek(identityFor('scope')), null)
})

test('a request without changes leaves the speculative load unused', async () => {
  requestChangesResource.clear()
  const load = mock.fn(async () => { throw new Error('No change') })
  await warmRequestChanges({ identityFor, knownScope: null, load, resolveTarget: async () => null, unchanged: () => true })
  assert.equal(requestChangesResource.getSnapshot(identityFor('scope')).error, null)
})

test('pinning a resolved latest list refreshes a stale pinned entry without a second load', () => {
  requestChangesResource.clear()
  const pinned = requestChangesSelectionIdentity('scope', 'request', 'rev-2')
  const older = { ...revisions, review_revision_id: 'rev-1' }
  requestChangesResource.write(pinned, older)
  requestChangesResource.invalidate(pinned)
  retainPinnedRequestChanges('scope', 'request', { revision: 'rev-2' }, revisions)
  assert.equal(requestChangesResource.isCurrent(pinned), true)
  assert.equal(requestChangesResource.peek(pinned), revisions)
})
