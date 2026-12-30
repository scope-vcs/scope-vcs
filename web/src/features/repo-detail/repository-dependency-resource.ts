import type {
  RepositoryDependencyCheckStatus,
  RepoSummaryResponse,
} from '../../api/types.generated'
import { createRepoResource, type RepoTopic } from './repo-resource'
import { isRetryableRepoError } from './repo-resource-fetch'
import { perPage } from '../../lib/page-state'
import { onViewerChange } from '../../lib/viewer-state'
import { repoResourceScope } from './repo-resource-scope'

const DEPENDENCY_POLL_DELAY_MS = 5_000
const FAILED_DEPENDENCY_POLL_DELAY_MS = 30_000

export type PollScheduler = (poll: () => void, delayMs: number) => () => void

type DependencyStatusResponse = { status: RepositoryDependencyCheckStatus }

export function isUnfinishedDependencyStatus(status: RepositoryDependencyCheckStatus) {
  return status === 'Pending' || status === 'Updating'
}

export function createRepositoryDependencyResource<
  T extends DependencyStatusResponse = DependencyStatusResponse,
>({
  name,
  invalidatedBy = ['content', 'dependencies'],
  maxEntries = 16,
  retainsAcrossChanges = true,
  schedulePoll = browserPollScheduler,
  shouldPoll = (value: T) => isUnfinishedDependencyStatus(value.status),
}: {
  name: string
  invalidatedBy?: readonly RepoTopic[]
  maxEntries?: number
  retainsAcrossChanges?: boolean
  schedulePoll?: PollScheduler
  shouldPoll?: (value: T) => boolean
}) {
  const polls = perPage(() => new Map<string, () => void>())
  const cache = createRepoResource<T>({
    name,
    invalidatedBy,
    forgetsOnChange: !retainsAcrossChanges,
    dropsValueOn: () => !retainsAcrossChanges,
    onInvalidate: stopPoll,
    maxEntries,
    maxWeight: 16 * 1024 * 1024,
    weightOf: (value) => JSON.stringify(value).length * 2,
  })

  function stopPoll(identity: string) {
    polls().get(identity)?.()
    polls().delete(identity)
  }

  function stopPolls() {
    for (const identity of polls().keys()) stopPoll(identity)
  }
  onViewerChange(stopPolls)

  function updatePoll(
    identity: string,
    value: T | null,
  ) {
    const retryFailedLoad = value === null && isRetryableRepoError(cache.getSnapshot(identity).error)
    const delayMs = retryFailedLoad || (value !== null && shouldPoll(value))
      ? DEPENDENCY_POLL_DELAY_MS
      : value?.status === 'Failed' ? FAILED_DEPENDENCY_POLL_DELAY_MS : null
    if (delayMs === null) {
      stopPoll(identity)
      return
    }
    if (polls().has(identity)) return
    polls().set(identity, schedulePoll(() => {
      polls().delete(identity)
      cache.invalidate(identity)
    }, delayMs))
  }

  async function ensure(
    identity: string,
    version: string,
    load: (signal: AbortSignal) => Promise<T>,
  ) {
    const value = await cache.ensure(identity, version, load)
    updatePoll(identity, value)
    return value
  }

  function invalidate(identity: string) {
    stopPoll(identity)
    cache.invalidate(identity)
  }

  return {
    subscribe: (identity: string, listener: () => void) => cache.subscribe(identity, listener),
    getSnapshot: cache.getSnapshot,
    getServerSnapshot: cache.getServerSnapshot,
    peek: cache.peek,
    ensure,
    invalidate,
    seed(identity: string, value: T, version = '') {
      cache.seed(identity, value, version)
      updatePoll(identity, value)
    },
    write(identity: string, value: T, version = '') {
      cache.write(identity, value, version)
      updatePoll(identity, value)
    },
    clear() {
      stopPolls()
      cache.clear()
    },
  }
}

export function repositoryDependencyIdentity(
  repo: RepoSummaryResponse,
  viewerId: string | null,
) {
  return repo.access.actor === 'Public' || viewerId === null
    ? null
    : repoResourceScope(repo, viewerId)
}

function browserPollScheduler(poll: () => void, delayMs: number) {
  const timer = globalThis.setTimeout(poll, delayMs)
  const nodeTimer = timer as { unref?: () => void }
  nodeTimer.unref?.()
  return () => globalThis.clearTimeout(timer)
}
