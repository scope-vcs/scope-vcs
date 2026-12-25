import type {
  GitHubWorkflowJobLogResponse,
  GitHubWorkflowRunDetailResponse,
  GitHubWorkflowRunResponse,
} from '@/api/types.generated'
import { isNotFoundError } from '../../api/http'
import { perPage } from '../../lib/page-state'
import { whenPageVisible } from '../../lib/page-visibility'
import { useEffect } from 'react'
import { createRepoResource, repoResourceKey, type RepoChange } from '../repo-detail/repo-resource'

const RECHECK_INTERVAL_MS = 15_000

export const githubWorkflowRunDetailResource = createRepoResource<GitHubWorkflowRunDetailResponse>({
  name: 'githubWorkflowRunDetail',
  invalidatedBy: ['checks', 'workflowRun'],
  affectedBy: affectsRunKey,
  dropsValueOn: isNotFoundError,
  maxEntries: 16,
  maxWeight: 16 * 1024 * 1024,
  weightOf: (value) => JSON.stringify(value).length * 2,
})

export function githubWorkflowRunDetailIdentity(scope: string, runId: string) {
  return repoResourceKey(scope, runId)
}

export type GitHubWorkflowRunDetailLoad = (signal: AbortSignal) => Promise<GitHubWorkflowRunDetailResponse>

const fetchedAt = new WeakMap<GitHubWorkflowRunDetailResponse, number>()

export function recordingFetch(load: GitHubWorkflowRunDetailLoad): GitHubWorkflowRunDetailLoad {
  return async (signal) => {
    const detail = await load(signal)
    fetchedAt.set(detail, Date.now())
    return detail
  }
}

export function startGitHubWorkflowRunDetail(
  scope: string,
  run: GitHubWorkflowRunResponse,
  load: GitHubWorkflowRunDetailLoad,
) {
  const identity = githubWorkflowRunDetailIdentity(scope, String(run.id))
  const snapshot = githubWorkflowRunDetailResource.getSnapshot(identity)
  const cached = snapshot.value?.run
  const row = { run, jobs: [], jobs_not_read_yet: true, opening_job_id: null, opening_job_log: null }
  if (!cached) {
    githubWorkflowRunDetailResource.seed(identity, row, 'row')
  } else if (cached.status !== 'completed' && run.status === 'completed') {
    githubWorkflowRunDetailResource.write(identity, row, 'row')
  } else if (!snapshot.pending && run.updated_at_unix > cached.updated_at_unix) {
    githubWorkflowRunDetailResource.invalidate(identity)
  }
  void githubWorkflowRunDetailResource.load(identity, '', recordingFetch(load)).catch(() => {})
}

function affectsRunKey(change: RepoChange, key: string[]) {
  return change.runId === undefined || key[0] === String(change.runId)
}

const logsAwaitingAnswer = perPage(() => new Set<string>())

function recheckIfStillPending(identity: string) {
  if (logsAwaitingAnswer().has(identity)) return
  logsAwaitingAnswer().add(identity)
  const unsubscribe = githubWorkflowJobLogResource.subscribe(identity, () => {
    const snapshot = githubWorkflowJobLogResource.getSnapshot(identity)
    if (snapshot.pending) return
    unsubscribe()
    logsAwaitingAnswer().delete(identity)
    if (snapshot.value?.state === 'pending') githubWorkflowJobLogResource.invalidate(identity)
  })
}

export const githubWorkflowJobLogResource = createRepoResource<GitHubWorkflowJobLogResponse>({
  name: 'githubWorkflowJobLog',
  invalidatedBy: ['checks', 'workflowRun'],
  dropsValueOn: isNotFoundError,
  affectedBy: (change, key, { identity, snapshot }) => {
    if (!affectsRunKey(change, key)) return false
    if (change.expired) return true
    if (snapshot.pending) recheckIfStillPending(identity)
    return !snapshot.pending && snapshot.value?.state === 'pending'
  },
  maxEntries: 24,
  maxWeight: 16 * 1024 * 1024,
  weightOf: (value) => value.state === 'kept' ? value.text.length * 2 : 0,
})

export function githubWorkflowJobLogIdentity(scope: string, runId: string, jobKey: string) {
  return repoResourceKey(scope, runId, jobKey)
}

export function useGitHubWorkflowRunRecheck(
  identity: string | null,
  mutable: boolean,
) {
  useEffect(() => {
    if (!identity) return
    const recheck = () => {
      if (!githubWorkflowRunDetailResource.getSnapshot(identity).pending) {
        githubWorkflowRunDetailResource.invalidate(identity)
      }
    }
    const cached = githubWorkflowRunDetailResource.peek(identity)
    const fresh = cached !== null && Date.now() - (fetchedAt.get(cached) ?? 0) < RECHECK_INTERVAL_MS
    if (cached !== null && !fresh) recheck()
    const onFocus = () => {
      if (document.visibilityState === 'visible') recheck()
    }
    window.addEventListener('focus', onFocus)
    window.addEventListener('online', recheck)
    document.addEventListener('visibilitychange', onFocus)
    const interval = mutable ? window.setInterval(whenPageVisible(recheck), RECHECK_INTERVAL_MS) : undefined
    return () => {
      window.removeEventListener('focus', onFocus)
      window.removeEventListener('online', recheck)
      document.removeEventListener('visibilitychange', onFocus)
      window.clearInterval(interval)
    }
  }, [identity, mutable])
}
