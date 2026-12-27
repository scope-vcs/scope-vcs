import { requestQueueIdentity, requestQueueResource } from '../requests/workspace/request-queue-cache'
import assert from 'node:assert/strict'
import test from 'node:test'
import type { GitHubWorkflowJobLogResponse, GitHubWorkflowRunDetailResponse, RepoChangeEvent } from '../../api/types.generated'
import { repositoryActivityIdentity, repositoryActivityResource } from './repository-activity-resource'
import { requestActivityIdentity, requestActivityResource } from '../requests/detail/request-activity-resource'
import { createRepoResource, invalidateRepoResources, rereadLostRepoResources, repoResourceKey, resyncTopics, topicsOf } from './repo-resource'
import { homeResource, homeRunsResource, themeResource } from './repo-appearance-resources'
import { parseHome } from './home-layout'
import { resetViewerState } from '../../lib/viewer-state'
import { SignInRequiredError } from '../../api/sign-in-required'
import { TemporaryFailureError } from '../../api/temporary-failure'
import { repositoryDependencyClosureResource, repositoryRequestDependenciesResource } from './repository-dependency-map-resources'
import { historyFeedResource } from '../history/history-resource-cache'
import { repoContentCacheKey, repoContentResource, repoFileSummaryResource } from './repo-content-cache'
import { repoFileCacheKey, repoFileResource } from './repo-file-cache'
import { loadMoreRequestDiscussionReferences, reloadDiscussionReferences, requestDiscussionReferenceIdentity, requestDiscussionReferenceResource } from '../requests/changes/request-changes-discussion-references'
import { githubWorkflowRunsIdentity, githubWorkflowRunsResource } from '../runs/github-workflow-runs-resource'
import { githubWorkflowJobLogIdentity, githubWorkflowJobLogResource, githubWorkflowRunDetailIdentity, githubWorkflowRunDetailResource, loadingRunDetail } from '../runs/github-workflow-run-detail-resource'
import { githubWorkflowNamesResource } from '../runs/github-workflow-names-resource'
import { deferred } from '../requests/discussion/request-discussion-test-fixtures'
import { repoGitHubChecksResource } from './repo-github-checks-resource'
import { requestChangesResource, requestChangesSelectionIdentity } from '../requests/changes/request-changes-resource'
import { requestAttachmentResource, requestAttachmentResourceIdentity } from '../requests/attachments/request-attachment-resource'
import type { RequestAttachmentLimitsResponse } from '../../api/types.generated'
import '../../lib/page-state-test-fixtures'

const event = (kind: RepoChangeEvent['kind']): RepoChangeEvent => ({ repo_id: 'repo', incarnation_id: 'incarnation', kind, version: 2 })
function invalidate(scope: string, change?: RepoChangeEvent, resync?: { versioned?: boolean }) {
  invalidateRepoResources(scope, change ? topicsOf(change, resync) : resyncTopics(resync))
}
function seed() {
  requestQueueResource.clear()
  const page = { requests: [], next_cursor: null, next_attention_at_unix: null }
  for (const scope of ['viewer-a', 'viewer-b']) for (const view of ['private', 'public']) requestQueueResource.write(requestQueueIdentity(scope, view), { pages: { active: page, unclaimed: page, set_aside: page, done: page } })
  requestQueueResource.write(requestQueueIdentity('viewer-a', 'private', 'needle'), { pages: { active: page, unclaimed: page, set_aside: page, done: page } })
  repositoryActivityResource.clear()
  requestActivityResource.clear()
  repositoryDependencyClosureResource.clear()
  repositoryActivityResource.write(repositoryActivityIdentity('viewer-a', 'public'), { view: 'public', entry: null, head_oid: 'head' })
  repositoryActivityResource.write(repositoryActivityIdentity('viewer-a', 'agent'), { view: 'agent', entry: null, head_oid: 'agent-head' })
  repositoryActivityResource.write(repositoryActivityIdentity('viewer-b', 'public'), { view: 'public', entry: null, head_oid: 'other' })
  for (const id of ['one', 'two']) requestActivityResource.write(requestActivityIdentity('viewer-a', id), { events: [], through_position: 1 })
  repositoryDependencyClosureResource.write('viewer-a', { error: null, matrix: null, status: 'Pending' })
  historyFeedResource.clear()
  historyFeedResource.write('viewer-a\0public\0all', { entries: [], next_cursor: null })
}

test('repository changes refresh only the topics their reason can affect', () => {
  const everything = ['summary', 'repository', 'home', 'theme', 'content', 'dependencies', 'requestList', 'request', 'requestHead', 'requestTimeline', 'requestDiscussion', 'requestAttachments', 'checks', 'workflowRun']
  for (const [reason, topics] of [
    ['metadata-updated', ['summary', 'repository']],
    ['github-connection-changed', ['summary', 'repository', 'checks']],
    ['request-checks-updated', ['summary', 'requestList', 'checks']],
    ['request-rated', ['summary', 'requestList', 'request', 'requestTimeline']],
    ['request-started', ['summary', 'requestList', 'request', 'requestTimeline', 'requestHead']],
    ['push-received', ['summary', 'repository', 'content', 'dependencies', 'requestList', 'request', 'requestHead']],
    ['request-merged', ['summary', 'repository', 'content', 'dependencies', 'requestList', 'request', 'requestHead', 'requestTimeline']],
    ['member-removed', ['summary', 'repository', 'content', 'requestList', 'request', 'requestTimeline']],
    ['contributor-deleted', ['summary', 'repository', 'content', 'requestList', 'request', 'requestTimeline']],
    ['config-applied', everything],
    ['repo-changed', everything],
    ['repository-transferred', everything],
  ] as const) {
    const changes = topicsOf(event({ RepositoryChanged: { reason } }))
    assert.deepEqual(changes.map(({ topic }) => topic), topics, reason)
    assert.deepEqual(changes.find(({ topic }) => topic === 'summary'), { topic: 'summary', version: 2 }, reason)
  }
  assert.deepEqual(topicsOf(event({ RepositoryChanged: { reason: 'home-updated' } })), [{ topic: 'home' }])
  assert.deepEqual(topicsOf({ ...event({ RepositoryChanged: { reason: 'metadata-updated' } }), version: 0 }), [{ topic: 'summary' }, { topic: 'repository' }])
})

test('repository caches require a positive retention budget', () => {
  assert.throws(() => createRepoResource({ name: 'empty', invalidatedBy: ['home'], maxEntries: 0 }), RangeError)
})

test('saved home and theme survive navigation and offline refresh but not access loss or sign-out', async () => {
  const home = repoResourceKey('maya', 'private')
  const theme = repoResourceKey('maya', 'personal')
  const layout = { layout: parseHome('<p>My reviews</p>') }
  const colors = { theme: '{"name":"Mine"}', version: 1, loadedAt: Date.now() }
  const leave = homeResource.subscribe(home, () => {})
  const leaveTheme = themeResource.subscribe(theme, () => {})
  homeResource.write(home, layout)
  themeResource.write(theme, colors)
  leave()
  leaveTheme()
  const change = (reason: string) => invalidate('maya', event({ RepositoryChanged: { reason } }))
  change('push-received')
  await homeResource.load(home, '', async () => assert.fail('unrelated push refetched the layout'))
  await themeResource.load(theme, '', async () => assert.fail('unrelated push refetched the theme'))
  assert.equal(homeResource.peek(repoResourceKey('maya', 'public')), null)
  change('home-updated')
  assert.equal(themeResource.getSnapshot(theme).stale, false)
  const offline = async () => { throw new TypeError('offline') }
  await homeResource.ensure(home, '', offline)
  assert.ok(homeResource.getSnapshot(home).error)
  change('theme-updated')
  assert.equal(themeResource.getSnapshot(theme).stale, false)
  change('personal-theme-updated')
  assert.equal(homeResource.getSnapshot(home).stale, false)
  await themeResource.ensure(theme, '', offline)
  assert.ok(themeResource.getSnapshot(theme).error)
  assert.equal(homeResource.peek(home), layout)
  assert.equal(themeResource.peek(theme), colors)
  const denied = async () => { throw new SignInRequiredError() }
  homeResource.invalidate(home)
  themeResource.invalidate(theme)
  await homeResource.ensure(home, '', denied)
  await themeResource.ensure(theme, '', denied)
  assert.equal(homeResource.peek(home), null)
  assert.equal(themeResource.peek(theme), null)
  homeResource.write(home, layout)
  themeResource.write(theme, colors)
  resetViewerState()
  assert.equal(homeResource.peek(home), null)
  assert.equal(themeResource.peek(theme), null)
})

test('request changes target one request and leave latest repository activity reusable', () => {
  seed()
  const revisions = { comparison: null, review_revision_id: null, revisions: [], has_earlier_revisions: false }
  requestChangesResource.write(requestChangesSelectionIdentity('viewer-a', 'one'), revisions)
  requestAttachmentResource.write(requestAttachmentResourceIdentity('viewer-a', 'one'), { attachments: [], limits: {} as RequestAttachmentLimitsResponse, mediaCacheKey: 'media' })
  invalidate('viewer-a', event({ RequestTimelineChanged: {
    request_id: 'one', discussion_id: 'discussion', through_position: 2, view: 'public',
  } }))
  assert.equal(requestQueueResource.getSnapshot(requestQueueIdentity('viewer-a', 'private')).stale, true)
  assert.equal(requestQueueResource.getSnapshot(requestQueueIdentity('viewer-a', 'public')).stale, true)
  assert.equal(requestQueueResource.getSnapshot(requestQueueIdentity('viewer-b', 'private')).stale, false)
  assert.equal(requestActivityResource.getSnapshot(requestActivityIdentity('viewer-a', 'one')).stale, true)
  assert.equal(requestActivityResource.getSnapshot(requestActivityIdentity('viewer-a', 'two')).stale, false)
  assert.equal(repositoryActivityResource.getSnapshot(repositoryActivityIdentity('viewer-a', 'public')).stale, false)
  assert.equal(repositoryDependencyClosureResource.getSnapshot('viewer-a').stale, false)
  assert.equal(requestChangesResource.getSnapshot(requestChangesSelectionIdentity('viewer-a', 'one')).stale, false, 'discussion activity leaves revisions alone')
  assert.equal(requestAttachmentResource.getSnapshot(requestAttachmentResourceIdentity('viewer-a', 'one')).stale, false, 'attachment bindings publish their own event')
})

test('a finished main analysis leaves the request dependency diff loading, and a main change refreshes it', async () => {
  seed()
  repositoryRequestDependenciesResource.clear()
  const key = repoResourceKey('viewer-a', 'request', 'one')
  const diff = { status: 'Ready' as const, diff: null, error: null }
  let finish = () => {}
  let signal: AbortSignal | undefined
  const loading = repositoryRequestDependenciesResource.ensure(key, '', (loadSignal) => {
    signal = loadSignal
    return new Promise((resolve) => { finish = () => resolve(diff) })
  })
  await Promise.resolve()
  invalidate('viewer-a', event('DependenciesChanged'))
  assert.equal(signal?.aborted, false)
  assert.equal(repositoryDependencyClosureResource.getSnapshot('viewer-a').stale, true)
  finish()
  assert.equal(await loading, diff)
  invalidate('viewer-a', event('DependenciesChanged'))
  assert.equal(repositoryRequestDependenciesResource.getSnapshot(key).stale, false)
  for (const reason of ['request-merged', 'push-received', 'config-applied']) {
    repositoryRequestDependenciesResource.write(key, diff)
    invalidate('viewer-a', event({ RepositoryChanged: { reason } }), { versioned: true })
    assert.equal(repositoryRequestDependenciesResource.getSnapshot(key).stale, true, reason)
  }
})

test('refreshing a diff reloads the pages the reviewer opened with fresh cursors', async () => {
  const key = requestDiscussionReferenceIdentity('viewer-a', 'one', 'comparison')
  requestDiscussionReferenceResource.write(key, { discussions: [], next_cursor: 'old', snapshot_version: 1 })
  await loadMoreRequestDiscussionReferences(key, async () => ({ discussions: [], next_cursor: null, snapshot_version: 1 }))
  requestDiscussionReferenceResource.invalidate(key)
  const cursors: (string | undefined)[] = []
  const result = await reloadDiscussionReferences(key, async (cursor) => {
    cursors.push(cursor)
    return { discussions: [], next_cursor: cursor ? 'third' : 'new', snapshot_version: 2 }
  })
  assert.deepEqual(cursors, [undefined, 'new'])
  assert.equal(result.next_cursor, 'third')
})

test('a pushed revision refreshes its retained code and discussion references', () => {
  seed()
  requestDiscussionReferenceResource.clear()
  repoContentResource.clear()
  repoFileResource.clear()
  const code = { scope: 'viewer-a', repoId: 'repo', view: 'public', contentVersion: 0, version: { kind: 'request', id: 'one' } } as const
  const identities = [code, { ...code, version: { kind: 'request', id: 'two' } } as const, { ...code, version: { kind: 'main' } } as const, { ...code, scope: 'viewer-b' }]
  const oldFile = { content: { kind: 'text' as const, text: 'old' }, highlightedHtml: null, oid: 'old', path: 'README.md', size_bytes: 3, label: 'public' }
  for (const identity of identities) {
    repoContentResource.write(repoContentCacheKey(identity), { clone_remote_url: 'remote', files: [] }, '0')
    repoFileResource.write(repoFileCacheKey({ ...identity, path: 'README.md' }), oldFile, '0')
  }
  const page = { discussions: [], next_cursor: null, snapshot_version: 1 }
  const pushed = requestDiscussionReferenceIdentity('viewer-a', 'one', 'latest')
  const sibling = requestDiscussionReferenceIdentity('viewer-a', 'two', 'latest')
  const otherViewer = requestDiscussionReferenceIdentity('viewer-b', 'one', 'latest')
  for (const identity of [pushed, sibling, otherViewer]) requestDiscussionReferenceResource.write(identity, page)
  invalidate('viewer-a', event({ RequestStateChanged: { request_id: 'one', view: 'public' } }))
  assert.equal(requestDiscussionReferenceResource.getSnapshot(pushed).stale, true)
  assert.equal(requestDiscussionReferenceResource.getSnapshot(sibling).stale, false)
  assert.equal(requestDiscussionReferenceResource.getSnapshot(otherViewer).stale, false)
  for (const identity of identities) {
    assert.equal(repoContentResource.getSnapshot(repoContentCacheKey(identity)).stale, identity === code)
    assert.equal(repoFileResource.getSnapshot(repoFileCacheKey({ ...identity, path: 'README.md' })).stale, identity === code)
  }
  assert.equal(repoFileResource.peek(repoFileCacheKey({ ...code, path: 'README.md' })), oldFile)
})

test('GitHub workflow runs refresh the retained GitHub run lists and check list, not the request queues', () => {
  seed()
  const checks = { workflows: [], checks: [] }
  repoGitHubChecksResource.write('viewer-a', checks)
  repoGitHubChecksResource.write('viewer-b', checks)
  githubWorkflowRunsResource.clear()
  const runs = {
    list: { actions_url: 'https://github.com/octo/repo/actions', workflow_runs: [], next_cursor: null },
    pages: 1,
  }
  const all = githubWorkflowRunsIdentity('viewer-a', null)
  const lint = githubWorkflowRunsIdentity('viewer-a', 'lint')
  const other = githubWorkflowRunsIdentity('viewer-b', null)
  for (const identity of [all, lint, other]) githubWorkflowRunsResource.write(identity, runs)
  const page = { configured: true, github: runs.list }
  homeRunsResource.write('viewer-a', page)
  homeRunsResource.write('viewer-b', page)
  githubWorkflowNamesResource.write('viewer-a', { workflows: ['ci'] })
  githubWorkflowNamesResource.write('viewer-b', { workflows: ['ci'] })
  invalidate('viewer-a', event('GitHubWorkflowRunsChanged'))
  assert.equal(homeRunsResource.getSnapshot('viewer-a').stale, true)
  assert.equal(homeRunsResource.getSnapshot('viewer-b').stale, false)
  assert.equal(githubWorkflowRunsResource.getSnapshot(all).stale, true)
  assert.equal(githubWorkflowRunsResource.getSnapshot(lint).stale, true)
  assert.equal(githubWorkflowRunsResource.peek(all), runs)
  assert.equal(githubWorkflowRunsResource.getSnapshot(other).stale, false)
  assert.equal(githubWorkflowNamesResource.getSnapshot('viewer-a').stale, true)
  assert.equal(githubWorkflowNamesResource.peek('viewer-a')?.workflows[0], 'ci')
  assert.equal(githubWorkflowNamesResource.getSnapshot('viewer-b').stale, false)
  assert.equal(repoGitHubChecksResource.getSnapshot('viewer-a').stale, true)
  assert.equal(repoGitHubChecksResource.peek('viewer-a'), checks)
  assert.equal(repoGitHubChecksResource.getSnapshot('viewer-b').stale, false)
  assert.equal(requestQueueResource.getSnapshot(requestQueueIdentity('viewer-a', 'private')).stale, false)
  assert.equal(repositoryActivityResource.getSnapshot(repositoryActivityIdentity('viewer-a', 'public')).stale, false)

  githubWorkflowRunsResource.write(all, runs)
  githubWorkflowNamesResource.write('viewer-a', { workflows: ['ci'] })
  repoGitHubChecksResource.write('viewer-a', checks)
  invalidate('viewer-a', event({ RepositoryChanged: { reason: 'request-checks-updated' } }))
  assert.equal(githubWorkflowRunsResource.getSnapshot(all).stale, true)
  assert.equal(githubWorkflowNamesResource.getSnapshot('viewer-a').stale, true)
  assert.equal(repoGitHubChecksResource.getSnapshot('viewer-a').stale, true)
})

const openRun = githubWorkflowRunDetailIdentity('viewer-a', '7')
const FAILED_LOG: GitHubWorkflowJobLogResponse = { state: 'kept', text: 'assertion failed', truncated: false, fetched: false }
const runDetail = (opening_job_id: number | null, opening_job_log: GitHubWorkflowJobLogResponse | null): GitHubWorkflowRunDetailResponse => ({
  run: {
    id: 7, workflow_name: 'ci', branch: 'main', head_oid: 'a'.repeat(40), event: 'push', status: 'in_progress',
    conclusion: null, html_url: '', run_started_at_unix: 1, updated_at_unix: 1, request_id: null,
  },
  jobs: [], jobs_not_read_yet: false, opening_job_id, opening_job_log,
})
const jobFinished = () => invalidate('viewer-a', event({ GitHubWorkflowRunChanged: { github_run_id: 7 } }))

test('a burst of job events lets the load in flight finish, then loads once more; a reconnect restarts it', async (t) => {
  githubWorkflowRunDetailResource.clear()
  const answers = Array.from({ length: 4 }, () => deferred<GitHubWorkflowRunDetailResponse>())
  const signals: AbortSignal[] = []
  const load = loadingRunDetail(openRun, (_held, signal) => {
    signals.push(signal)
    return answers[signals.length - 1]!.promise
  })
  t.after(githubWorkflowRunDetailResource.subscribe(openRun, () => {
    if (githubWorkflowRunDetailResource.getSnapshot(openRun).stale) void ensure()
  }))
  const ensure = () => githubWorkflowRunDetailResource.ensure(openRun, '', load)
  const first = ensure()
  await Promise.resolve()
  for (let count = 0; count < 5; count++) jobFinished()
  assert.equal(signals.length, 1)
  assert.equal(signals[0]!.aborted, false)
  answers[0]!.resolve(runDetail(1, null))
  await first
  assert.equal(githubWorkflowRunDetailResource.peek(openRun)?.opening_job_id, 1)
  const second = ensure()
  await Promise.resolve()
  assert.equal(signals.length, 2)
  invalidate('viewer-a')
  await Promise.resolve()
  assert.equal(signals[1]!.aborted, true)
  answers[1]!.resolve(runDetail(1, null))
  await second
  answers[2]!.resolve(runDetail(3, null))
  await ensure()
  assert.equal(githubWorkflowRunDetailResource.peek(openRun)?.opening_job_id, 3)
  assert.equal(githubWorkflowRunDetailResource.getSnapshot(openRun).stale, false)
  assert.equal(signals.length, 3)
})

test('a refresh names the failed log it holds, keeps it when it is left out, and takes any other answer', async () => {
  githubWorkflowRunDetailResource.clear()
  githubWorkflowJobLogResource.clear()
  const held: Array<string | null> = []
  const refresh = async (answer: GitHubWorkflowRunDetailResponse) => {
    jobFinished()
    await githubWorkflowRunDetailResource.ensure(openRun, '', loadingRunDetail(openRun, async (jobId) => {
      held.push(jobId)
      return answer
    }))
    return githubWorkflowRunDetailResource.peek(openRun)?.opening_job_log
  }
  assert.deepEqual(await refresh(runDetail(1, FAILED_LOG)), FAILED_LOG)
  assert.deepEqual(await refresh(runDetail(1, null)), FAILED_LOG)
  assert.equal(await refresh(runDetail(2, null)), null)
  githubWorkflowJobLogResource.write(githubWorkflowJobLogIdentity('viewer-a', '7', '2'), FAILED_LOG)
  assert.deepEqual(await refresh(runDetail(2, null)), FAILED_LOG)
  assert.deepEqual(await refresh(runDetail(2, { state: 'expired' })), { state: 'expired' })
  assert.deepEqual(held, [null, '1', '1', '2', '2'])
})

test('lag recovery invalidates retained resources only in their scope and a sync invalidates none', () => {
  for (const [kind, stale] of [['Lagged', true], [{ Synced: { through_unix_ms: 1 } }, false]] as const) {
    seed()
    invalidate('viewer-a', event(kind))
    assert.equal(requestQueueResource.getSnapshot(requestQueueIdentity('viewer-a', 'private')).stale, stale)
    assert.equal(repositoryActivityResource.getSnapshot(repositoryActivityIdentity('viewer-a', 'public')).stale, stale)
    assert.equal(repositoryDependencyClosureResource.getSnapshot('viewer-a').stale, stale)
    assert.equal(requestQueueResource.getSnapshot(requestQueueIdentity('viewer-b', 'private')).stale, false)
  }
})

test('public code with unchanged version refreshes retained tree and file on repository changes', async () => {
  repoContentResource.clear()
  repoFileResource.clear()
  const identity = { scope: 'viewer-a', repoId: 'repo', view: 'public' as const, contentVersion: 0, version: { kind: 'main' } as const }
  const treeKey = repoContentCacheKey(identity)
  const fileKey = repoFileCacheKey({ ...identity, path: 'README.md' })
  let loads = 0
  const loadTree = async () => { loads += 1; return { clone_remote_url: 'remote', files: [] } }
  const oldFile = { content: { kind: 'text' as const, text: 'old' }, highlightedHtml: null, oid: 'old', path: 'README.md', size_bytes: 3, label: 'public' as const }
  await repoContentResource.load(treeKey, '', loadTree)
  await repoContentResource.load(treeKey, '', loadTree)
  repoFileResource.write(fileKey, oldFile)
  repoFileSummaryResource.write(treeKey, { file_count: 1, landing_path: 'README.md' })
  assert.equal(loads, 1)
  invalidate('viewer-a', event({ RepositoryChanged: { reason: 'push' } }))
  assert.equal(repoContentResource.getSnapshot(treeKey).stale, true)
  assert.equal(repoFileSummaryResource.getSnapshot(treeKey).stale, true)
  assert.equal(repoFileResource.getSnapshot(fileKey).stale, true)
  assert.equal(repoFileResource.peek(fileKey), oldFile)
  await repoContentResource.load(treeKey, '', loadTree)
  await repoFileResource.load(fileKey, '', async () => ({ ...oldFile, oid: 'new', content: { kind: 'text', text: 'new' } }))
  assert.equal(loads, 2)
  assert.equal(repoFileResource.peek(fileKey)?.oid, 'new')
  for (const alternate of [{ ...identity, scope: 'viewer-b' }, { ...identity, view: 'private' as const }, { ...identity, contentVersion: 1 }]) {
    assert.equal(repoContentResource.peek(repoContentCacheKey(alternate)), null)
    assert.equal(repoFileResource.peek(repoFileCacheKey({ ...alternate, path: 'README.md' })), null)
  }
  invalidate('viewer-a')
  assert.equal(repoFileResource.getSnapshot(fileKey).stale, true)
})


test('a lost read is asked for again at most three times and a refused one never', async () => {
  const resource = createRepoResource<{ text: string }>({ name: 'lost-reads', invalidatedBy: ['content'] })
  const reads = new Map<string, number>()
  const open = async (scope: string, key: string, answer: () => Promise<{ text: string }>) => {
    const identity = repoResourceKey(scope, key)
    await resource.ensure(identity, '', () => {
      reads.set(identity, (reads.get(identity) ?? 0) + 1)
      return answer()
    })
    return reads.get(identity)
  }
  const lost = () => Promise.reject<{ text: string }>(new TemporaryFailureError())
  const refused = () => Promise.reject<{ text: string }>(new Error('repository access denied'))
  const reopenAll = async () => [await open('mine', 'lost', lost), await open('mine', 'refused', refused), await open('other', 'lost', lost)]

  assert.deepEqual(await reopenAll(), [1, 1, 1])
  for (const calls of [2, 3, 4, 4, 4]) {
    rereadLostRepoResources('mine')
    assert.deepEqual(await reopenAll(), [calls, 1, 1])
  }
  resource.invalidate(repoResourceKey('mine', 'lost'))
  assert.equal(await open('mine', 'lost', () => Promise.resolve({ text: 'back' })), 5)
  rereadLostRepoResources('mine')
  assert.equal(resource.peek(repoResourceKey('mine', 'lost'))?.text, 'back')
  resource.invalidate(repoResourceKey('mine', 'lost'))
  assert.equal(await open('mine', 'lost', lost), 6)
  rereadLostRepoResources('mine')
  assert.equal(await open('mine', 'lost', lost), 7)
})
