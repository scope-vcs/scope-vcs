import { requestQueueIdentity, requestQueueResource } from '../requests/workspace/request-queue-cache'
import assert from 'node:assert/strict'
import test from 'node:test'
import type { RepoChangeEvent } from '../../api/types.generated'
import { repositoryActivityIdentity, repositoryActivityResource } from './repository-activity-resource'
import { requestActivityIdentity, requestActivityResource } from '../requests/detail/request-activity-resource'
import { invalidateRepoResources, repoChangeGeneration, resyncTopics, topicsOf } from './repo-resource'
import { repositoryDependencyClosureResource } from './repository-dependency-map-resources'
import { historyFeedResource } from '../history/history-resource-cache'
import { repoContentCacheKey, repoContentResource } from './repo-content-cache'
import { repoFileCacheKey, repoFileResource } from './repo-file-cache'
import { requestDiscussionReferenceIdentity, requestDiscussionReferenceResource } from '../requests/changes/request-changes-discussion-references'
import { runsPageResource, seedGitHubWorkflowRuns } from '../runs/runs-page-resource'
import { githubWorkflowRunsIdentity, githubWorkflowRunsResource } from '../runs/github-workflow-runs-resource'
import { githubWorkflowNamesResource } from '../runs/github-workflow-names-resource'
import { repoGitHubChecksResource } from './repo-github-checks-resource'
import {
  githubWorkflowJobLogIdentity,
  githubWorkflowJobLogResource,
  githubWorkflowRunDetailIdentity,
  githubWorkflowRunDetailResource,
} from '../runs/github-workflow-run-detail-resource'
import type { GitHubWorkflowRunDetailResponse } from '../../api/types.generated'
import { HttpError } from '../../api/http'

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

test('repository updates invalidate retained activity even when its page is unmounted', () => {
  seed()
  invalidate('viewer-a', event({ RepositoryChanged: { reason: 'push' } }))
  assert.equal(requestQueueResource.getSnapshot(requestQueueIdentity('viewer-a', 'private')).stale, true)
  assert.equal(requestQueueResource.getSnapshot(requestQueueIdentity('viewer-a', 'public')).stale, true)
  assert.equal(requestQueueResource.getSnapshot(requestQueueIdentity('viewer-a', 'private', 'needle')).stale, true)
  assert.equal(requestQueueResource.getSnapshot(requestQueueIdentity('viewer-b', 'private')).stale, false)
  assert.equal(requestQueueResource.peek(requestQueueIdentity('viewer-a', 'private'))?.pages.active.requests.length, 0)
  assert.equal(repositoryActivityResource.getSnapshot(repositoryActivityIdentity('viewer-a', 'public')).stale, true)
  assert.equal(repositoryActivityResource.peek(repositoryActivityIdentity('viewer-a', 'public'))?.head_oid, 'head')
  assert.equal(repositoryActivityResource.getSnapshot(repositoryActivityIdentity('viewer-a', 'agent')).stale, true)
  assert.equal(repositoryActivityResource.peek(repositoryActivityIdentity('viewer-a', 'agent'))?.head_oid, 'agent-head')
  assert.equal(repositoryActivityResource.getSnapshot(repositoryActivityIdentity('viewer-b', 'public')).stale, false)
  assert.equal(requestActivityResource.getSnapshot(requestActivityIdentity('viewer-a', 'one')).stale, true)
  assert.equal(repositoryDependencyClosureResource.getSnapshot('viewer-a').stale, true)
})

test('repository changes refresh only the topics their reason can affect', () => {
  const everything = ['summary', 'repository', 'content', 'dependencies', 'requestList', 'request', 'requestHead', 'requestTimeline', 'requestAttachments', 'checks', 'workflowRun']
  for (const [reason, topics] of [
    ['metadata-updated', ['summary', 'repository']],
    ['github-connection-changed', ['summary', 'repository', 'checks']],
    ['request-checks-updated', ['summary', 'requestList', 'request', 'checks']],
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
  assert.deepEqual(topicsOf({ ...event({ RepositoryChanged: { reason: 'metadata-updated' } }), version: 0 }), [{ topic: 'summary' }, { topic: 'repository' }])
})

test('a metadata update leaves retained requests and code reusable', () => {
  seed()
  invalidate('viewer-a', event({ RepositoryChanged: { reason: 'metadata-updated' } }))
  assert.equal(historyFeedResource.getSnapshot('viewer-a\0public\0all').stale, true)
  assert.equal(requestQueueResource.getSnapshot(requestQueueIdentity('viewer-a', 'private')).stale, false)
  assert.equal(requestActivityResource.getSnapshot(requestActivityIdentity('viewer-a', 'one')).stale, false)
  assert.equal(repositoryActivityResource.getSnapshot(repositoryActivityIdentity('viewer-a', 'public')).stale, false)
  assert.equal(repositoryDependencyClosureResource.getSnapshot('viewer-a').stale, false)
})

test('account deletions refresh history and activity, whose authors carry no content version', () => {
  for (const reason of ['contributor-deleted', 'member-removed']) {
    seed()
    invalidate('viewer-a', event({ RepositoryChanged: { reason } }))
    assert.equal(historyFeedResource.getSnapshot('viewer-a\0public\0all').stale, true, reason)
    assert.equal(repositoryActivityResource.getSnapshot(repositoryActivityIdentity('viewer-a', 'public')).stale, true, reason)
    assert.equal(requestActivityResource.getSnapshot(requestActivityIdentity('viewer-a', 'one')).stale, true, reason)
  }
})

test('repository changes refresh the retained Runs page so a new GitHub connection replaces the offer', () => {
  runsPageResource.clear()
  for (const scope of ['viewer-a', 'viewer-b']) runsPageResource.write(scope, { kind: 'not-connected', configured: true })
  invalidate('viewer-a', event('DependenciesChanged'))
  assert.equal(runsPageResource.getSnapshot('viewer-a').stale, false)
  invalidate('viewer-a', event({ RepositoryChanged: { reason: 'github-connected' } }))
  assert.equal(runsPageResource.getSnapshot('viewer-a').stale, true)
  assert.deepEqual(runsPageResource.peek('viewer-a'), { kind: 'not-connected', configured: true })
  assert.equal(runsPageResource.getSnapshot('viewer-b').stale, false)
})

test('a fetched Runs page refreshes only missing or stale single-page run lists so multi-page or fresh lists stay intact', () => {
  githubWorkflowRunsResource.clear()
  githubWorkflowNamesResource.clear()
  const list = githubWorkflowRunsIdentity('viewer-a', null)
  const runs = (actions_url: string) => ({ actions_url, workflow_runs: [], next_cursor: null })
  const names = (workflows: string[]) => ({ workflows })
  seedGitHubWorkflowRuns('viewer-a', runs('first'), names(['ci']))
  assert.deepEqual(githubWorkflowRunsResource.peek(list), { list: runs('first'), pages: 1 })
  assert.equal(githubWorkflowRunsResource.getSnapshot(list).stale, false)
  invalidate('viewer-a', event('GitHubWorkflowRunsChanged'))
  seedGitHubWorkflowRuns('viewer-a', runs('refreshed'), names(['lint']))
  assert.deepEqual(githubWorkflowRunsResource.peek(list), { list: runs('refreshed'), pages: 1 })
  assert.deepEqual(githubWorkflowNamesResource.peek('viewer-a'), names(['lint']))
  assert.equal(githubWorkflowRunsResource.getSnapshot(list).stale, false)
  githubWorkflowRunsResource.write(list, { list: runs('loaded'), pages: 2 })
  invalidate('viewer-a', event('GitHubWorkflowRunsChanged'))
  seedGitHubWorkflowRuns('viewer-a', runs('third'), names(['deploy']))
  assert.deepEqual(githubWorkflowRunsResource.peek(list), { list: runs('loaded'), pages: 2 })
  assert.equal(githubWorkflowRunsResource.getSnapshot(list).stale, true)
  assert.deepEqual(githubWorkflowNamesResource.peek('viewer-a'), names(['deploy']))
})

test('request changes target one request and leave latest repository activity reusable', () => {
  seed()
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

test('dependency completion invalidates only the retained dependency report', () => {
  seed()
  invalidate('viewer-a', event('DependenciesChanged'))
  assert.equal(repositoryDependencyClosureResource.getSnapshot('viewer-a').stale, true)
  assert.equal(repositoryActivityResource.getSnapshot(repositoryActivityIdentity('viewer-a', 'public')).stale, false)
  assert.equal(requestActivityResource.getSnapshot(requestActivityIdentity('viewer-a', 'one')).stale, false)
})

test('GitHub workflow runs refresh the retained GitHub run lists, check list and request queues', () => {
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
  githubWorkflowNamesResource.write('viewer-a', { workflows: ['ci'] })
  githubWorkflowNamesResource.write('viewer-b', { workflows: ['ci'] })
  invalidate('viewer-a', event('GitHubWorkflowRunsChanged'))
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
  assert.equal(requestQueueResource.getSnapshot(requestQueueIdentity('viewer-a', 'private')).stale, true)
  assert.equal(repositoryActivityResource.getSnapshot(repositoryActivityIdentity('viewer-a', 'public')).stale, false)

  githubWorkflowRunsResource.write(all, runs)
  githubWorkflowNamesResource.write('viewer-a', { workflows: ['ci'] })
  repoGitHubChecksResource.write('viewer-a', checks)
  invalidate('viewer-a', event({ RepositoryChanged: { reason: 'request-checks-updated' } }))
  assert.equal(githubWorkflowRunsResource.getSnapshot(all).stale, true)
  assert.equal(githubWorkflowNamesResource.getSnapshot('viewer-a').stale, true)
  assert.equal(repoGitHubChecksResource.getSnapshot('viewer-a').stale, true)
})

test('a GitHub job report refreshes only its run, keeping what the run shows', () => {
  seed()
  githubWorkflowRunsResource.clear()
  githubWorkflowRunDetailResource.clear()
  const detail = { run: {}, jobs: [], jobs_not_read_yet: false } as unknown as GitHubWorkflowRunDetailResponse
  const reported = githubWorkflowRunDetailIdentity('viewer-a', '7')
  const sibling = githubWorkflowRunDetailIdentity('viewer-a', '8')
  const otherScope = githubWorkflowRunDetailIdentity('viewer-b', '7')
  const list = githubWorkflowRunsIdentity('viewer-a', null)
  for (const identity of [reported, sibling, otherScope]) githubWorkflowRunDetailResource.write(identity, detail)
  githubWorkflowRunsResource.write(list, {
    list: { actions_url: 'https://github.com/octo/repo/actions', workflow_runs: [], next_cursor: null },
    pages: 1,
  })
  invalidate('viewer-a', event({ GitHubWorkflowRunChanged: { github_run_id: 7 } }))
  assert.equal(githubWorkflowRunDetailResource.getSnapshot(reported).stale, true)
  assert.equal(githubWorkflowRunDetailResource.peek(reported), detail)
  assert.equal(githubWorkflowRunDetailResource.getSnapshot(sibling).stale, false)
  assert.equal(githubWorkflowRunDetailResource.getSnapshot(otherScope).stale, false)
  assert.equal(githubWorkflowRunsResource.getSnapshot(list).stale, false)

  invalidate('viewer-a', event('GitHubWorkflowRunsChanged'))
  assert.equal(githubWorkflowRunDetailResource.getSnapshot(sibling).stale, true)
  assert.equal(githubWorkflowRunDetailResource.getSnapshot(otherScope).stale, false)
})

test('a GitHub run report asks again only for its logs still being read', () => {
  githubWorkflowJobLogResource.clear()
  const pending = githubWorkflowJobLogIdentity('viewer-a', '7', '70')
  const kept = githubWorkflowJobLogIdentity('viewer-a', '7', '71')
  const otherRun = githubWorkflowJobLogIdentity('viewer-a', '8', '80')
  githubWorkflowJobLogResource.write(pending, { state: 'pending' })
  githubWorkflowJobLogResource.write(kept, { state: 'kept', text: 'done', truncated: false, fetched: false })
  githubWorkflowJobLogResource.write(otherRun, { state: 'pending' })
  invalidate('viewer-a', event({ GitHubWorkflowRunChanged: { github_run_id: 7 } }))
  assert.equal(githubWorkflowJobLogResource.getSnapshot(pending).stale, true)
  assert.equal(githubWorkflowJobLogResource.getSnapshot(kept).stale, false)
  assert.equal(githubWorkflowJobLogResource.getSnapshot(otherRun).stale, false)
})

test('retention and resync ask again for every cached GitHub log in the repository and refresh its run lists', () => {
  githubWorkflowJobLogResource.clear()
  const kept = githubWorkflowJobLogIdentity('viewer-a', '7', '71')
  const otherScope = githubWorkflowJobLogIdentity('viewer-b', '7', '71')
  const log = { state: 'kept' as const, text: 'done', truncated: false, fetched: false }
  const list = githubWorkflowRunsIdentity('viewer-a', null)
  const runs = {
    list: { actions_url: 'https://github.com/octo/repo/actions', workflow_runs: [], next_cursor: null },
    pages: 1,
  }
  for (const change of [event('GitHubWorkflowRunsExpired'), undefined]) {
    githubWorkflowJobLogResource.write(kept, log)
    githubWorkflowJobLogResource.write(otherScope, log)
    githubWorkflowRunsResource.write(list, runs)
    invalidate('viewer-a', change)
    assert.equal(githubWorkflowJobLogResource.getSnapshot(kept).stale, true)
    assert.equal(githubWorkflowJobLogResource.peek(kept), log)
    assert.equal(githubWorkflowJobLogResource.getSnapshot(otherScope).stale, false)
    assert.equal(githubWorkflowRunsResource.getSnapshot(list).stale, true)
  }
})

test('a GitHub run or log that is no longer found drops what it showed', async () => {
  githubWorkflowJobLogResource.clear()
  githubWorkflowRunDetailResource.clear()
  const detail = githubWorkflowRunDetailIdentity('viewer-a', '7')
  const log = githubWorkflowJobLogIdentity('viewer-a', '7', '71')
  const offline = githubWorkflowJobLogIdentity('viewer-a', '7', '72')
  githubWorkflowRunDetailResource.write(detail, { run: {}, jobs: [], jobs_not_read_yet: false } as unknown as GitHubWorkflowRunDetailResponse)
  const kept = { state: 'kept' as const, text: 'done', truncated: false, fetched: false }
  githubWorkflowJobLogResource.write(log, kept)
  githubWorkflowJobLogResource.write(offline, kept)
  const notFound = async () => { throw new HttpError(404, { code: 'not_found', message: 'Not found', retryable: false }) }
  githubWorkflowRunDetailResource.invalidate(detail)
  await githubWorkflowRunDetailResource.ensure(detail, '', notFound)
  githubWorkflowJobLogResource.invalidate(log)
  await githubWorkflowJobLogResource.ensure(log, '', notFound)
  githubWorkflowJobLogResource.invalidate(offline)
  await githubWorkflowJobLogResource.ensure(offline, '', async () => { throw new HttpError(503, { code: 'service_unavailable', message: 'Unavailable', retryable: true }) })
  assert.equal(githubWorkflowRunDetailResource.peek(detail), null)
  assert.equal(githubWorkflowJobLogResource.peek(log), null)
  assert.equal(githubWorkflowJobLogResource.peek(offline), kept)
})

test('a GitHub run report during a log request keeps that request and asks again only if it answers pending', async () => {
  githubWorkflowJobLogResource.clear()
  const fetched = { state: 'kept' as const, text: 'done', truncated: false, fetched: true }
  for (const [job, answer, stale] of [['72', { state: 'pending' as const }, true], ['73', fetched, false]] as const) {
    const identity = githubWorkflowJobLogIdentity('viewer-a', '7', job)
    let respond!: () => void
    const responded = new Promise<void>((resolve) => { respond = resolve })
    const request = githubWorkflowJobLogResource.ensure(identity, '', async () => {
      await responded
      return answer
    })
    invalidate('viewer-a', event({ GitHubWorkflowRunChanged: { github_run_id: 7 } }))
    invalidate('viewer-a', event({ GitHubWorkflowRunChanged: { github_run_id: 7 } }))
    respond()
    assert.deepEqual(await request, answer)
    assert.equal(githubWorkflowJobLogResource.getSnapshot(identity).stale, stale, job)
  }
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

test('versioned resyncs leave content-versioned resources to the reloaded repository version', () => {
  for (const kind of ['Lagged', undefined] as const) {
    seed()
    invalidate('viewer-a', kind && event(kind), { versioned: true })
    assert.equal(repositoryActivityResource.getSnapshot(repositoryActivityIdentity('viewer-a', 'public')).stale, false)
    assert.equal(repositoryDependencyClosureResource.getSnapshot('viewer-a').stale, false)
    assert.equal(requestQueueResource.getSnapshot(requestQueueIdentity('viewer-a', 'private')).stale, true)
    assert.equal(historyFeedResource.getSnapshot('viewer-a\0public\0all').stale, true)
  }
  seed()
  invalidate('viewer-a', event({ RepositoryChanged: { reason: 'push' } }), { versioned: true })
  assert.equal(repositoryActivityResource.getSnapshot(repositoryActivityIdentity('viewer-a', 'public')).stale, true)
  assert.equal(repositoryDependencyClosureResource.getSnapshot('viewer-a').stale, true)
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
  assert.equal(loads, 1)
  invalidate('viewer-a', event({ RepositoryChanged: { reason: 'push' } }))
  assert.equal(repoContentResource.getSnapshot(treeKey).stale, true)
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

test('retained files count their highlighted markup against the file cache budget', () => {
  repoFileResource.clear()
  const identity = { scope: 'viewer-a', repoId: 'repo', view: 'public' as const, contentVersion: 0, version: { kind: 'main' } as const }
  const key = (path: string) => repoFileCacheKey({ ...identity, path })
  const highlightedHtml = 'x'.repeat(2 * 1024 * 1024 - 1_024)
  for (let index = 0; index < 7; index += 1) {
    const path = `${index}.rs`
    repoFileResource.write(key(path), {
      content: { kind: 'text', text: 'fn main() {}\n' },
      highlightedHtml,
      label: 'public',
      oid: path,
      path,
      size_bytes: 13,
    })
  }
  assert.equal(repoFileResource.peek(key('0.rs')), null)
  assert.equal(repoFileResource.peek(key('1.rs'))?.oid, '1.rs')

  const size_bytes = 25 * 1024 * 1024
  repoFileResource.write(key('image.png'), {
    content: { kind: 'binary', oid: 'image-oid', size_bytes },
    highlightedHtml: null,
    label: 'public',
    oid: 'image-oid',
    path: 'image.png',
    size_bytes,
  })
  assert.equal(repoFileResource.peek(key('image.png'))?.oid, 'image-oid')
  assert.equal(repoFileResource.peek(key('1.rs'))?.oid, '1.rs')
})

test('an invalidation advances the change generation even with nothing retained', () => {
  const before = repoChangeGeneration()
  invalidateRepoResources('viewer-a', [{ topic: 'requestAttachments', requestId: 'unloaded' }])
  assert.equal(repoChangeGeneration(), before + 1)
})
