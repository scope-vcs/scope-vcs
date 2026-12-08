import assert from 'node:assert/strict'
import test from 'node:test'
import type {
  RepositoryActor,
  RepositoryDependencyCheckStatus,
  RepositoryDependencyProjectionsResponse,
  RepoSummaryResponse,
} from '../../api/types.generated'
import { resetViewerState } from '../../lib/viewer-state'
import { invalidateRepoResources } from './repo-resource'
import {
  createRepositoryDependencyProjectionsResource,
  repositoryDependencyWhatIfIdentity,
  repositoryDependencyWhatIfResource,
} from './repository-dependency-map-resources'
import {
  createRepositoryDependencyResource,
  repositoryDependencyIdentity,
} from './repository-dependency-resource'

function repo(actor: RepositoryActor): RepoSummaryResponse {
  return {
    access: {
      actor,
      can_change_file_visibility: actor !== 'Public',
      can_delete_repo: actor === 'Owner',
      can_manage_members: actor === 'Owner',
      can_push: actor !== 'Public',
      view: actor === 'Public' ? 'public' : 'private',
    },
    change_version: 4,
    content_version: 4,
    description: null,
    git_remote_url: 'https://example.com/acme/repo.git',
    id: 'repo-1',
    lifecycle_state: 'Ready',
    vcs_backend: 'git',
    name: 'repo',
    open_request_count: 0,
    owner_handle: 'acme',
    views: [],
    zones: [],
    website_url: null,
  }
}

function pollScheduler() {
  let scheduled: (() => void) | null = null
  let canceled = 0
  const delays: number[] = []
  return {
    schedule: (poll: () => void, delayMs: number) => {
      delays.push(delayMs)
      scheduled = poll
      return () => {
        canceled += 1
        scheduled = null
      }
    },
    fire() {
      assert.ok(scheduled, 'expected a scheduled poll')
      const poll = scheduled
      scheduled = null
      poll()
    },
    get pending() { return scheduled !== null },
    get canceled() { return canceled },
    delays,
  }
}

type TestDependencyResponse = {
  error: string | null
  status: RepositoryDependencyCheckStatus
}

test('polls a pending check until a terminal result is retained', async () => {
  const scheduler = pollScheduler()
  const resource = createRepositoryDependencyResource<TestDependencyResponse>({ schedulePoll: scheduler.schedule })
  const identity = 'repo-viewer-access'
  let status: RepositoryDependencyCheckStatus = 'Pending'
  let loads = 0
  const load = async (): Promise<TestDependencyResponse> => {
    loads += 1
    return { error: null, status }
  }

  await resource.ensure(identity, '4', load)
  assert.equal(loads, 1)
  assert.equal(scheduler.pending, true)

  scheduler.fire()
  assert.equal(resource.getSnapshot(identity).stale, true)
  assert.equal(resource.peek(identity)?.status, 'Pending')

  status = 'Ready'
  await resource.ensure(identity, '4', load)
  assert.equal(loads, 2)
  assert.equal(scheduler.pending, false)
  assert.equal(resource.peek(identity)?.status, 'Ready')
  assert.equal(scheduler.canceled, 0)
})

test('an event cancels a pending poll while retaining the previous result', async () => {
  const scheduler = pollScheduler()
  const resource = createRepositoryDependencyResource<TestDependencyResponse>({ schedulePoll: scheduler.schedule })
  const pending: TestDependencyResponse = {
    error: null,
    status: 'Updating',
  }

  await resource.ensure('repo', '4', async () => pending)
  resource.invalidate('repo')

  assert.equal(scheduler.canceled, 1)
  assert.equal(resource.getSnapshot('repo').stale, true)
  assert.equal(resource.peek('repo'), pending)
})

test('retries a failed poll without dropping its retained result', async () => {
  const scheduler = pollScheduler()
  const resource = createRepositoryDependencyResource<TestDependencyResponse>({ schedulePoll: scheduler.schedule })
  const updating: TestDependencyResponse = {
    error: null,
    status: 'Updating',
  }
  await resource.ensure('repo', '4', async () => updating)
  scheduler.fire()

  await resource.ensure('repo', '4', async () => {
    throw new Error('temporary outage')
  })

  assert.equal(resource.peek('repo'), updating)
  assert.equal(resource.getSnapshot('repo').error instanceof Error, true)
  assert.equal(scheduler.pending, true)
})

test('polls durable job failures less often than active checks', async () => {
  const scheduler = pollScheduler()
  const resource = createRepositoryDependencyResource<TestDependencyResponse>({ schedulePoll: scheduler.schedule })
  await resource.ensure('repo', '4', async () => ({
    error: null,
    status: 'Pending',
  }))
  scheduler.fire()
  await resource.ensure('repo', '4', async () => ({
    error: 'analyzer failed',
    status: 'Failed',
  }))

  assert.equal(scheduler.delays.length, 2)
  const [firstDelay, secondDelay] = scheduler.delays
  assert.ok(firstDelay !== undefined && secondDelay !== undefined)
  assert.ok(secondDelay > firstDelay)
})

test('a viewer change cancels polls so a returning viewer schedules fresh ones', async () => {
  const scheduler = pollScheduler()
  const resource = createRepositoryDependencyResource<TestDependencyResponse>({ schedulePoll: scheduler.schedule })
  await resource.ensure('repo', '4', async () => ({
    error: 'analyzer failed',
    status: 'Failed',
  }))

  resetViewerState()
  assert.equal(scheduler.pending, false)
  assert.equal(resource.peek('repo'), null)

  await resource.ensure('repo', '4', async () => ({
    error: null,
    status: 'Pending',
  }))
  assert.equal(scheduler.pending, true)
  assert.equal(scheduler.delays.length, 2)
  const [firstDelay, secondDelay] = scheduler.delays
  assert.ok(firstDelay !== undefined && secondDelay !== undefined)
  assert.ok(secondDelay < firstDelay)
})

function projections(
  status: RepositoryDependencyCheckStatus,
  viewStatuses: RepositoryDependencyCheckStatus[],
): RepositoryDependencyProjectionsResponse {
  return {
    commit_oid: 'head',
    error: null,
    projections: viewStatuses.map((viewStatus, index) => ({
      comparison_available: viewStatus === 'Ready',
      divergent_resolutions: [],
      edge_count: 0,
      error: null,
      gap_count: 0,
      node_count: 0,
      status: viewStatus,
      view_id: `view-${index}`,
      view_manifest_hash: null,
      view_name: `View ${index}`,
    })),
    status,
  }
}

test('keeps polling projections while any view is unfinished after the full view is ready', async () => {
  const scheduler = pollScheduler()
  const resource = createRepositoryDependencyProjectionsResource({ schedulePoll: scheduler.schedule })

  for (const unfinished of ['Pending', 'Updating'] as const) {
    await resource.ensure('repo', '4', async () => projections('Ready', ['Ready', unfinished]))
    assert.equal(scheduler.pending, true, unfinished)
    scheduler.fire()
  }

  await resource.ensure('repo', '4', async () => projections('Ready', ['Ready', 'Unsupported']))
  assert.equal(scheduler.pending, false)
  assert.equal(scheduler.delays.length, 2)
})

test('polls projections while the full view is unfinished even without view entries', async () => {
  const scheduler = pollScheduler()
  const resource = createRepositoryDependencyProjectionsResource({ schedulePoll: scheduler.schedule })

  await resource.ensure('repo', '4', async () => projections('Updating', []))
  assert.equal(scheduler.pending, true)
  scheduler.fire()

  await resource.ensure('repo', '4', async () => projections('Ready', ['Ready']))
  assert.equal(scheduler.pending, false)
})

test('hides public access and isolates changes in viewer or maintainer access', () => {
  const owner = repositoryDependencyIdentity(repo('Owner'), 'viewer-1')
  const member = repositoryDependencyIdentity(repo('Member'), 'viewer-1')
  const otherViewer = repositoryDependencyIdentity(repo('Member'), 'viewer-2')

  assert.equal(repositoryDependencyIdentity(repo('Public'), null), null)
  assert.equal(repositoryDependencyIdentity(repo('Owner'), null), null)
  assert.notEqual(owner, member)
  assert.notEqual(member, otherViewer)
})

test('keeps one what-if result per viewer and move and refreshes it when content or dependencies change', () => {
  const scope = repositoryDependencyIdentity(repo('Owner'), 'viewer-1')
  assert.ok(scope)
  const move = repositoryDependencyWhatIfIdentity(repo('Owner'), 'viewer-1', 'src/a.ts', 'public')
  assert.ok(move)
  assert.equal(repositoryDependencyWhatIfIdentity(repo('Public'), 'viewer-1', 'src/a.ts', 'public'), null)
  assert.equal(repositoryDependencyWhatIfIdentity(repo('Owner'), null, 'src/a.ts', 'public'), null)
  for (const other of [
    repositoryDependencyWhatIfIdentity(repo('Owner'), 'viewer-1', 'src/b.ts', 'public'),
    repositoryDependencyWhatIfIdentity(repo('Owner'), 'viewer-1', 'src/a.ts', 'private'),
    repositoryDependencyWhatIfIdentity(repo('Owner'), 'viewer-2', 'src/a.ts', 'public'),
  ]) assert.notEqual(other, move)

  for (const topic of ['content', 'dependencies'] as const) {
    repositoryDependencyWhatIfResource.clear()
    repositoryDependencyWhatIfResource.write(move, { error: null, status: 'Ready', what_if: null }, '4')
    assert.equal(repositoryDependencyWhatIfResource.getSnapshot(move).stale, false)
    invalidateRepoResources(scope, [{ topic }])
    assert.equal(repositoryDependencyWhatIfResource.getSnapshot(move).stale, true, topic)
  }
  repositoryDependencyWhatIfResource.clear()
})
