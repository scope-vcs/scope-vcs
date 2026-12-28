import assert from 'node:assert/strict'
import test, { mock } from 'node:test'
import type { RepoChangeEvent, RequestLinksResponse, RequestPresentationResponse, RequestStackNavigationResponse, RequestStateResponse } from '@/api/types.generated'
import { TemporaryFailureError } from '../../../api/temporary-failure'
import { invalidateRepoResources, rereadLostRepoResources, topicsOf } from '../../repo-detail/repo-resource'
import { resetViewerState } from '../../../lib/viewer-state'
import { deferred } from '../discussion/request-discussion-test-fixtures'
import { presentationReply } from '../presentation/presentation-reply'
import { type RequestStateValue, currentRequestChecks, loadRequestStateValue, loadStackChild, requestStateIdentity, requestStateResource } from './request-state-resource'
import '../../../lib/page-state-test-fixtures'

const identity = requestStateIdentity('viewer-access', 'request')
const event = (kind: RepoChangeEvent['kind']): RepoChangeEvent => ({ repo_id: 'repo', incarnation_id: 'incarnation', kind, version: 2 })
const NO_LINKS: RequestLinksResponse = { resolves: [], resolved_by: [], close_named: null, alternatives: [], derived_from: [], revision_id: null }
const NO_STACK: RequestStackNavigationResponse = {
  parent: null, ancestors: [], ancestors_unavailable: false, children: { requests: [], next_cursor: null },
}
test.beforeEach(() => requestStateResource.clear())

test('navigation and reopening share the complete request snapshot in the viewer access scope', async () => {
  const load = mock.fn(async () => ({ state: state() }))
  await Promise.all([loadRequestStateValue(identity, load), loadRequestStateValue(identity, load)])
  await loadRequestStateValue(identity, load)
  assert.equal(load.mock.callCount(), 1)
  assert.equal(requestStateResource.peek(identity)?.state?.checks.head_oid, 'head')
  assert.equal(requestStateResource.peek(requestStateIdentity('other-access', 'request')), null)
  requestStateResource.invalidate(identity)
  const retained = await loadRequestStateValue(identity, async () => { throw new Error('offline') })
  assert.equal(retained?.state?.detail.request.change?.head_oid, 'head')
  assert.equal((requestStateResource.getSnapshot(identity).error as Error).message, 'offline')
})

test('a request whose first read is lost opens its own error and recovers, while a refusal fails the page', async () => {
  const lost = async () => { throw new TemporaryFailureError() }
  assert.equal(await loadRequestStateValue(identity, lost), null)
  assert.ok(requestStateResource.getSnapshot(identity).error instanceof TemporaryFailureError)
  rereadLostRepoResources('viewer-access')
  const recovered = await requestStateResource.ensure(identity, '', async () => ({ state: state() }))
  assert.equal(recovered?.state?.detail.request.change?.head_oid, 'head')
  requestStateResource.clear()
  await assert.rejects(loadRequestStateValue(identity, async () => { throw new Error('access denied') }), /access denied/)
})

test('a presentation survives a failed lookup only for the same visible revision', async () => {
  const presentation = { html: '<section>Review</section>', visuals: {} }
  const original = await loadRequestStateValue(identity, async () => ({ state: state(), presentation }))
  requestStateResource.invalidate(identity)
  const retained = await loadRequestStateValue(identity, async () => ({ state: state(), presentation: undefined }))
  assert.equal(retained, original)

  const next = state()
  next.auto_merge.revision_id = 'next'
  requestStateResource.invalidate(identity)
  const changed = await loadRequestStateValue(identity, async () => ({ state: next, presentation: undefined }))
  assert.ok(changed)
  assert.equal(changed.presentation, undefined)

  assert.ok(original)
  requestStateResource.write(identity, original)
  requestStateResource.invalidate(identity)
  const cleared = await loadRequestStateValue(identity, async () => ({ state: state(), presentation: null }))
  assert.equal(cleared?.presentation, null)
})

test('a refresh downloads the presentation only when the page does not already show the current one', async () => {
  const layout = (html: string) => ({ html, visuals: {} })
  const published = (version: number, html: string | null, revision_id: string | null = 'revision'): RequestPresentationResponse =>
    ({ version, revision_id, presentation: html === null ? null : layout(html) })
  let downloads = 0
  const refresh = async (latest: RequestPresentationResponse | null | undefined, revision: string | null | false = 'revision') => {
    requestStateResource.invalidate(identity)
    downloads = 0
    const value = await loadRequestStateValue(identity, async (_signal, held) => {
      const current = revision === false ? null : state()
      if (current && revision !== false) current.auto_merge.revision_id = revision
      const presentation = presentationReply(current, latest, held)
      if (presentation) downloads += 1
      return { state: current, presentation }
    })
    return value?.presentation?.html ?? null
  }
  const expectShown = async (shown: Promise<string | null>, html: string | null, downloaded: boolean) => {
    assert.equal(await shown, html)
    assert.equal(downloads, downloaded ? 1 : 0)
  }

  await expectShown(refresh(published(1, 'draft', null), null), 'draft', true)
  await expectShown(refresh(published(1, 'draft', null), null), 'draft', true)
  await expectShown(refresh(published(2, 'first')), 'first', true)
  await expectShown(refresh(published(2, 'first')), 'first', false)
  await expectShown(refresh(undefined), 'first', false)
  await expectShown(refresh(published(3, 'republished')), 'republished', true)
  await expectShown(refresh(published(4, null)), null, false)
  await expectShown(refresh(published(5, 'restored')), 'restored', true)
  await expectShown(refresh(published(0, null, null)), null, false)
  await expectShown(refresh(published(5, 'restored')), 'restored', true)
  await expectShown(refresh(null, false), null, false)
  await expectShown(refresh(published(5, 'restored')), 'restored', true)
  await expectShown(refresh(published(5, 'restored'), 'next'), null, false)
  await expectShown(refresh(published(5, null, 'next'), 'next'), null, false)
  await expectShown(refresh(published(6, 'next', 'next'), 'next'), 'next', true)
  await expectShown(refresh(published(6, 'next', 'next'), 'next'), 'next', false)
})

for (const kind of [
  { RequestStateChanged: { request_id: 'request', view: 'public' } },
  { RequestTimelineChanged: { request_id: 'request', view: 'public', discussion_id: 'discussion', through_position: 2 } },
] satisfies RepoChangeEvent['kind'][]) {
  test(`a request event refreshes its retained snapshot only: ${JSON.stringify(kind)}`, () => {
    const other = requestStateIdentity('viewer-access', 'other')
    requestStateResource.write(identity, { state: state() })
    requestStateResource.write(other, { state: state() })
    invalidateRepoResources('viewer-access', topicsOf(event(kind)))
    assert.equal(requestStateResource.getSnapshot(identity).stale, true)
    assert.equal(requestStateResource.peek(identity)?.state?.auto_merge.can_cancel, true)
    assert.equal(requestStateResource.getSnapshot(other).stale, false)
  })
}

test('author records refresh on lifecycle changes but not on another request’s live activity', () => {
  const other = requestStateIdentity('viewer-access', 'other')
  const shown = state()
  shown.detail.author_record = { kind: 'first_request' }
  requestStateResource.write(identity, { state: shown })
  requestStateResource.write(other, { state: state() })
  invalidateRepoResources('viewer-access', topicsOf(event({ RequestTimelineChanged: { request_id: 'elsewhere', view: 'public', discussion_id: 'discussion', through_position: 2 } })))
  assert.equal(requestStateResource.getSnapshot(identity).stale, false, 'another discussion cannot change the author record')
  invalidateRepoResources('viewer-access', topicsOf(event({ RequestStateChanged: { request_id: 'elsewhere', view: 'public' } })))
  assert.equal(requestStateResource.getSnapshot(identity).stale, false)
  invalidateRepoResources('viewer-access', topicsOf(event({ RepositoryChanged: { reason: 'request-closed' } })))
  assert.equal(requestStateResource.getSnapshot(identity).stale, true)
})

test('workflow imports refresh run links only where check results exist', () => {
  const withoutChecks = state()
  withoutChecks.checks.checks = []
  const other = requestStateIdentity('viewer-access', 'other')
  requestStateResource.write(identity, { state: withoutChecks })
  requestStateResource.write(other, { state: state() })
  invalidateRepoResources('viewer-access', topicsOf(event('GitHubWorkflowRunsChanged')))
  assert.equal(requestStateResource.getSnapshot(identity).stale, false)
  assert.equal(requestStateResource.getSnapshot(other).stale, true)
  invalidateRepoResources('viewer-access', topicsOf(event({ RequestStateChanged: { request_id: 'request', view: 'public' } })))
  assert.equal(requestStateResource.getSnapshot(identity).stale, true)
})

for (const place of ['resolves', 'resolved_by', 'close_named', 'alternatives', 'derived_from'] as const) {
  test(`a request shown as a link refreshes the retained snapshot that shows it: ${place}`, () => {
    const other = requestStateIdentity('viewer-access', 'other')
    const shown = state()
    const linked = {
      id: 'linked', handle: 'linked', title: 'Linked', author: null,
      status: 'ChecksPending' as const, state: 'Open' as const, revision_id: 'current',
    }
    shown.detail.links = {
      ...shown.detail.links,
      [place]: place === 'close_named' ? linked : place === 'derived_from' ? [{ request: linked, revision_id: 'pin' }] : [linked],
    }
    requestStateResource.write(identity, { state: shown })
    requestStateResource.write(other, { state: state() })
    invalidateRepoResources('viewer-access', topicsOf(event({ RequestStateChanged: { request_id: 'linked', view: 'public' } })))
    assert.equal(requestStateResource.getSnapshot(identity).stale, true)
    assert.equal(requestStateResource.getSnapshot(other).stale, false)
  })
}

test('unrelated activity lets a pending request load finish before refreshing', async () => {
  const response = deferred<RequestStateValue>()
  const loading = loadRequestStateValue(identity, () => response.promise)
  await Promise.resolve()
  invalidateRepoResources('viewer-access', topicsOf(event('GitHubWorkflowRunsChanged')))
  invalidateRepoResources('viewer-access', topicsOf(event({ RequestStateChanged: { request_id: 'other', view: 'public' } })))
  response.resolve({ state: state() })
  assert.equal((await loading)?.state?.checks.head_oid, 'head')
  assert.equal(requestStateResource.getSnapshot(identity).stale, true)
  const refreshed = await loadRequestStateValue(identity, async () => ({ state: state('updated') }))
  assert.equal(refreshed?.state?.checks.head_oid, 'updated')
})

test('a late request load cannot restore the previous presentation or passing checks', async () => {
  const previous = state('first')
  previous.checks.outcome = 'clear'
  const response = deferred<RequestStateValue>()
  const loading = loadRequestStateValue(identity, () => response.promise)
  await Promise.resolve()
  const next = state('second')
  next.auto_merge.revision_id = 'second-revision'
  invalidateRepoResources('viewer-access', topicsOf(event({ RequestStateChanged: { request_id: 'request', view: 'public' } })))
  const refresh = deferred<RequestStateValue>()
  const refreshing = loadRequestStateValue(identity, () => refresh.promise)
  response.resolve({ state: previous, presentation: { html: '<p>First revision</p>', visuals: {} } })
  assert.equal(await loading, null)
  assert.equal(requestStateResource.peek(identity), null)
  refresh.resolve({ state: next, presentation: null })
  const result = await refreshing
  assert.ok(result)
  assert.equal(result.presentation, null)
  assert.equal(result.state?.checks.head_oid, 'second')
  assert.equal(result.state.checks.outcome, 'pending')
  assert.equal(requestStateResource.peek(identity), result)
})

test('stack continuation rechecks a changed child and propagates a real load failure', async () => {
  const response = deferred<RequestStateValue>()
  const load = mock.fn(async (): Promise<RequestStateValue> => ({ state: state('second') }))
  load.mock.mockImplementationOnce(() => response.promise)
  const child = loadStackChild(identity, () => true, load)
  await Promise.resolve()
  invalidateRepoResources('viewer-access', topicsOf(event({ RequestStateChanged: { request_id: 'request', view: 'public' } })))
  response.resolve({ state: state('first') })
  assert.equal((await child)?.change?.head_oid, 'second')
  requestStateResource.invalidate(identity)
  await assert.rejects(loadStackChild(identity, () => true, async () => { throw new Error('offline') }), /offline/)
})

test('viewer reset prevents a late navigation response from publishing retained data', async () => {
  const response = deferred<{ state: RequestStateResponse }>()
  const load = loadRequestStateValue(identity, () => response.promise)
  await Promise.resolve()
  resetViewerState()
  response.resolve({ state: state() })
  await assert.rejects(load, /Resource is no longer available/)
  assert.equal(requestStateResource.peek(identity), null)
})

function state(head: string | null = 'head'): RequestStateResponse {
  const mergeability = { status: 'ChecksPending' as const, current_main_oid: 'main', request_head_oid: head, reason: 'checks have not finished' }
  return {
    detail: {
      request: { id: 'request', change: head === null ? null : { head_oid: head }, mergeability },
      stack_navigation: NO_STACK,
      links: NO_LINKS,
    },
    checks: {
      request_id: 'request', head_oid: head, state: 'started', outcome: 'pending', message: null,
      checks: [{ name: 'checks', status: 'in_progress', conclusion: null, details_url: null, run: null }],
      can_approve: false, changes_github_workflows: false, changes_build_scripts: false, private_request_on_public_github: false, github_push: null, github_pull_request: null, review_bots: [] as RequestStateResponse['checks']['review_bots'], review_bots_enforced: false, mergeability,
    },
    auto_merge: { request_id: 'request', revision_id: 'revision', head_oid: head, intent: { id: 'intent', actor: { id: 'user', handle: 'adam' }, revision_id: 'revision', head_oid: head, status: 'Active', reason: null, created_at_unix: 1, updated_at_unix: 1 }, waiting_reason: 'Checks are running.', can_enable: false, can_cancel: true },
  } as RequestStateResponse
}

test('related stack events refresh retained navigation without crossing viewer access scopes', () => {
  const related = state()
  related.detail.stack_navigation = { parent: null, ancestors: [stackNode('parent')], ancestors_unavailable: false, children: { requests: [stackNode('child')], next_cursor: null } }
  requestStateResource.write(identity, { state: related })
  const unrelated = requestStateIdentity('viewer-access', 'unrelated')
  requestStateResource.write(unrelated, { state: state() })
  const otherAccess = requestStateIdentity('other-access', 'request')
  requestStateResource.write(otherAccess, { state: related })
  for (const requestId of ['parent', 'child']) {
    requestStateResource.write(identity, { state: related })
    invalidateRepoResources('viewer-access', topicsOf(event({ RequestStateChanged: { request_id: requestId, view: 'public' } })))
    assert.equal(requestStateResource.getSnapshot(identity).stale, true)
    assert.equal(requestStateResource.peek(identity)?.state?.detail.stack_navigation.ancestors[0]?.title, 'parent')
    assert.equal(requestStateResource.getSnapshot(unrelated).stale, false)
    assert.equal(requestStateResource.getSnapshot(otherAccess).stale, false)
  }
})

function stackNode(id: string) {
  return { id, handle: id, title: id, state: 'Open' as const, stack_status: 'main' as const, stack_depth: 1, head_oid: 'head', current_revision_id: 'revision' }
}

test('a passing check from another request or the previous head cannot appear as current evidence', () => {
  const current = state('updated')
  const passing = { ...current.checks, outcome: 'clear' as const }
  assert.equal(currentRequestChecks({ ...current, checks: passing }), passing)
  assert.equal(currentRequestChecks({ ...current, checks: { ...passing, head_oid: 'previous' } }), null)
  assert.equal(currentRequestChecks({ ...current, checks: { ...passing, request_id: 'other' } }), null)
  assert.equal(currentRequestChecks(state(null)), null)
})
