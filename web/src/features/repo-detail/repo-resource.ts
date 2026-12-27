import { TemporaryFailureError } from '../../api/temporary-failure'
import type { RepoChangeEvent } from '../../api/types.generated'
import { perPage } from '../../lib/page-state'
import { createCachedResource, type CachedResourceOptions, type CachedResourceStore } from '../../lib/cached-resource'

const REPO_TOPICS = [
  'summary',
  'repository',
  'home',
  'theme',
  'content',
  'dependencies',
  'requestList',
  'request',
  'requestHead',
  'requestTimeline',
  'requestDiscussion',
  'requestAttachments',
  'checks',
  'workflowRun',
] as const

export type RepoTopic = (typeof REPO_TOPICS)[number]

const MEMBERSHIP_TOPICS = ['summary', 'repository', 'requestList', 'request'] as const
const DEPARTURE_TOPICS = ['summary', 'repository', 'content', 'requestList', 'request', 'requestTimeline'] as const
const PUSH_TOPICS = ['summary', 'repository', 'content', 'dependencies', 'requestList', 'request', 'requestHead'] as const
const REQUEST_TOPICS = ['summary', 'requestList', 'request', 'requestTimeline'] as const
const REQUEST_REVISION_TOPICS = [...REQUEST_TOPICS, 'requestHead'] as const

const REPOSITORY_CHANGE_TOPICS = new Map<string, readonly RepoTopic[]>([
  ['home-updated', ['home']],
  ['metadata-updated', ['summary', 'repository']],
  ['github-connection-changed', ['summary', 'repository', 'checks']],
  ['member-added', MEMBERSHIP_TOPICS],
  ['member-removed', DEPARTURE_TOPICS],
  ['member-permissions-changed', MEMBERSHIP_TOPICS],
  ['invite-updated', MEMBERSHIP_TOPICS],
  ['invite-revoked', MEMBERSHIP_TOPICS],
  ['contributor-deleted', DEPARTURE_TOPICS],
  ['push-received', PUSH_TOPICS],
  ['first-push-applied', PUSH_TOPICS],
  ['request-merged', [...PUSH_TOPICS, 'requestTimeline']],
  ['request-checks-updated', ['summary', 'requestList', 'checks']],
  ['request-started', REQUEST_REVISION_TOPICS],
  ['request-submitted', REQUEST_REVISION_TOPICS],
  ['request-closed', REQUEST_REVISION_TOPICS],
  ['request-reopened', REQUEST_REVISION_TOPICS],
  ['request-deleted', REQUEST_REVISION_TOPICS],
  ['request-revised', REQUEST_REVISION_TOPICS],
  ['request-stack-updated', REQUEST_REVISION_TOPICS],
  ['request-work-changed', REQUEST_REVISION_TOPICS],
  ['request-rated', REQUEST_TOPICS],
  ['request-identity-edited', REQUEST_TOPICS],
  ['request-links-changed', REQUEST_TOPICS],
  ['request-invitee-added', REQUEST_TOPICS],
  ['request-invitee-removed', REQUEST_TOPICS],
  ['request-invitee-left', REQUEST_TOPICS],
  ['request-attention-changed', REQUEST_TOPICS],
])

const CONTENT_ADVANCES: ReadonlySet<string> = new Set(['push-received', 'first-push-applied', 'request-merged', 'config-applied'])

export type RepoChange = {
  topic: RepoTopic
  requestId?: string
  runId?: number
  themeTarget?: 'personal' | 'repository'
  workflowRunsOnly?: true
  expired?: true
  version?: number
  versionFollows?: true
}

type RepoResync = {
  versioned?: boolean
}

type RepoResourceOptions<T extends object> = Omit<CachedResourceOptions<T>, 'retainAcrossViewers' | 'maxEntries'> & {
  maxEntries?: number
  invalidatedBy: readonly RepoTopic[]
  forgetsOnChange?: boolean
  coalesceOnChange?: (changes: RepoChange[], key: string[]) => boolean
  affectedBy?: (change: RepoChange, key: string[], entry: RepoResourceEntry<T>) => boolean
  onInvalidate?: (identity: string) => void
  keyIn?: (scope: string, entry: RepoResourceEntry<T>) => string[] | null
  supersedes?: readonly RepoTopic[]
}

type RepoResourceEntry<T extends object> = {
  identity: string
  snapshot: ReturnType<CachedResourceStore<T>['getSnapshot']>
}

type RegisteredRepoResource = {
  invalidateFor: (scope: string, changes: RepoChange[]) => boolean
  rereadLost: (scope: string) => void
  supersedes: readonly RepoTopic[]
}

const repoResources: RegisteredRepoResource[] = []
const REREADS_PER_LOST_READ = 3

export function repoResourceKey(scope: string, ...parts: Array<string | number>) {
  return [scope, ...parts].join('\0')
}

export function repoResourceKeyParts(scope: string, identity: string) {
  if (identity === scope) return []
  return identity.startsWith(`${scope}\0`) ? identity.slice(scope.length + 1).split('\0') : null
}

export function createRepoResource<T extends object>({
  invalidatedBy,
  maxEntries = 12,
  forgetsOnChange = false,
  coalesceOnChange,
  affectedBy = () => true,
  onInvalidate,
  keyIn = (scope, { identity }) => repoResourceKeyParts(scope, identity),
  supersedes = [],
  ...options
}: RepoResourceOptions<T>) {
  if (maxEntries === 0) throw new RangeError('Repository resources must retain at least one entry')
  const cache = createCachedResource<T>({ ...options, maxEntries })
  const rereads = perPage(() => new Map<string, number>())
  const resource = {
    ...cache,
    supersedes,
    invalidateFor(scope: string, changes: RepoChange[]) {
      const relevant = changes.filter((change) => invalidatedBy.includes(change.topic))
      let invalidated = false
      if (relevant.length === 0) return invalidated
      for (const identity of cache.identities()) {
        const entry = { identity, snapshot: cache.getSnapshot(identity) }
        const key = keyIn(scope, entry)
        if (!key || !relevant.some((change) => affectedBy(change, key, entry))) continue
        onInvalidate?.(identity)
        invalidated = true
        if (forgetsOnChange) cache.remove(identity)
        else cache.invalidate(identity, coalesceOnChange?.(relevant, key))
      }
      return invalidated
    },
    rereadLost(scope: string) {
      for (const identity of cache.identities()) {
        const snapshot = cache.getSnapshot(identity)
        if (snapshot.version !== null && snapshot.error === null && !snapshot.pending && !snapshot.stale) rereads().delete(identity)
        const reread = rereads().get(identity) ?? 0
        if (!(snapshot.error instanceof TemporaryFailureError) || reread === REREADS_PER_LOST_READ || !keyIn(scope, { identity, snapshot })) continue
        rereads().set(identity, reread + 1)
        onInvalidate?.(identity)
        cache.invalidate(identity)
      }
    },
  }
  repoResources.push(resource)
  return resource
}

export function affectsRequestKey(change: RepoChange, key: string[]) {
  return change.requestId === undefined || key[0] === change.requestId
}

const generations = perPage(() => ({ change: 0, timeline: 0 }))

export function repoChangeGeneration() {
  return generations().change
}

export function repoTimelineGeneration() {
  return generations().timeline
}

export function invalidateRepoResources(scope: string, changes: RepoChange[]) {
  generations().change += 1
  if (changes.some(({ topic }) => topic === 'requestTimeline' || topic === 'requestDiscussion')) generations().timeline += 1
  let remaining = changes
  for (const resource of repoResources) {
    if (resource.supersedes.length > 0 && resource.invalidateFor(scope, changes)) {
      remaining = remaining.filter(({ topic }) => !resource.supersedes.includes(topic))
    }
  }
  for (const resource of repoResources) {
    if (resource.supersedes.length === 0) resource.invalidateFor(scope, remaining)
  }
}

export function rereadLostRepoResources(scope: string) {
  for (const resource of repoResources) resource.rereadLost(scope)
}

export function resyncTopics({ versioned = false }: RepoResync = {}): RepoChange[] {
  return everyTopic()
    .filter(({ topic }) => !versioned || (topic !== 'content' && topic !== 'dependencies' && topic !== 'requestHead'))
    .map((change) => change.topic === 'workflowRun' ? { ...change, expired: true } : change)
}

export function topicsOf(event: RepoChangeEvent, { versioned = false }: RepoResync = {}): RepoChange[] {
  const { kind } = event
  const summary: RepoChange = { topic: 'summary', ...event.version === 0 ? {} : { version: event.version } }
  const requestList: RepoChange = { topic: 'requestList' }
  if (typeof kind === 'string') {
    switch (kind) {
      case 'Lagged':
        return resyncTopics({ versioned })
      case 'DependenciesChanged':
        return [{ topic: 'dependencies' }, summary]
      case 'GitHubWorkflowRunsChanged':
        return [{ topic: 'checks', workflowRunsOnly: true }, requestList]
      case 'GitHubWorkflowRunsExpired':
        return [{ topic: 'checks', workflowRunsOnly: true }, requestList, { topic: 'workflowRun', expired: true }]
      default:
        return unhandledKind(kind)
    }
  }
  if ('Synced' in kind) return []
  if ('RepositoryChanged' in kind) {
    const { reason } = kind.RepositoryChanged
    if (reason === 'theme-updated') return [{ topic: 'theme', themeTarget: 'repository' }]
    if (reason === 'personal-theme-updated') return [{ topic: 'theme', themeTarget: 'personal' }]
    const topics = REPOSITORY_CHANGE_TOPICS.get(reason) ?? REPO_TOPICS
    const content: RepoChange = versioned && CONTENT_ADVANCES.has(reason) ? { topic: 'content', versionFollows: true } : { topic: 'content' }
    return topics.map((topic) => topic === 'summary' ? summary : topic === 'content' ? content : { topic })
  }
  if ('GitHubWorkflowRunChanged' in kind) {
    return [{ topic: 'workflowRun', runId: kind.GitHubWorkflowRunChanged.github_run_id }]
  }
  if ('RequestStateChanged' in kind) {
    const requestId = kind.RequestStateChanged.request_id
    return [{ topic: 'request', requestId }, { topic: 'requestHead', requestId }, requestList, summary]
  }
  if ('RequestTimelineChanged' in kind) {
    return [{ topic: 'requestDiscussion', requestId: kind.RequestTimelineChanged.request_id }, requestList]
  }
  if ('RequestAttachmentChanged' in kind) {
    return [{ topic: 'requestAttachments', requestId: kind.RequestAttachmentChanged.request_id }, summary]
  }
  return unhandledKind(kind)
}

function everyTopic(): RepoChange[] {
  return REPO_TOPICS.map((topic) => ({ topic }))
}

function unhandledKind(kind: never): never {
  throw new Error(`Unhandled repository change: ${JSON.stringify(kind)}`)
}
