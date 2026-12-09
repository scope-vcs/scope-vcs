import assert from 'node:assert/strict'
import test from 'node:test'
import type { GitHubWorkflowRunDetailResponse, GitHubWorkflowRunResponse } from '@/api/types.generated'
import {
  githubWorkflowRunDetailIdentity,
  githubWorkflowRunDetailResource,
  startGitHubWorkflowRunDetail,
} from './github-workflow-run-detail-resource'

const identity = githubWorkflowRunDetailIdentity('viewer-a', '7')

function run(overrides: Partial<GitHubWorkflowRunResponse>): GitHubWorkflowRunResponse {
  return {
    id: 7, workflow_name: 'ci', branch: 'main', head_oid: 'a'.repeat(40), event: 'push',
    status: 'completed', conclusion: 'success', html_url: 'https://github.com/octo/repo/actions/runs/7',
    run_started_at_unix: 100, updated_at_unix: 200, request_id: null, ...overrides,
  }
}

function cached(overrides: Partial<GitHubWorkflowRunResponse>): GitHubWorkflowRunDetailResponse {
  const job = {
    id: 70, name: 'test', status: 'in_progress', conclusion: null, started_at_unix: 100,
    completed_at_unix: null, html_url: '', steps: [],
  } satisfies GitHubWorkflowRunDetailResponse['jobs'][number]
  return { run: run(overrides), jobs: [job], jobs_not_read_yet: false, opening_job_id: 70, opening_job_log: null }
}

function opened(row: GitHubWorkflowRunResponse) {
  startGitHubWorkflowRunDetail('viewer-a', row, () => new Promise(() => {}))
  return githubWorkflowRunDetailResource.getSnapshot(identity)
}

test('opening a run that finished since it was shown running replaces the running view with the finished row', () => {
  githubWorkflowRunDetailResource.clear()
  const running = cached({ status: 'in_progress', conclusion: null, updated_at_unix: 150 })
  githubWorkflowRunDetailResource.write(identity, running)
  const stillRunning = opened(run({ status: 'in_progress', conclusion: null, updated_at_unix: 175 }))
  assert.equal(stillRunning.value, running)
  assert.equal(stillRunning.pending, true)
  const finished = run({})
  const snapshot = opened(finished)
  assert.deepEqual(snapshot.value, {
    run: finished, jobs: [], jobs_not_read_yet: true, opening_job_id: null, opening_job_log: null,
  })
  assert.equal(snapshot.pending, true)
})

test('opening a rerun of a finished run keeps its view while it refreshes, and an unchanged finished run stays as cached', async () => {
  githubWorkflowRunDetailResource.clear()
  const finished = cached({ updated_at_unix: 200 })
  githubWorkflowRunDetailResource.write(identity, finished)
  const unchanged = opened(run({}))
  assert.equal(unchanged.value, finished)
  assert.equal(unchanged.pending, false)
  let starts = 0
  let aborts = 0
  const rerunRow = run({ status: 'in_progress', conclusion: null, updated_at_unix: 300 })
  const track = (signal: AbortSignal) => {
    starts += 1
    signal.addEventListener('abort', () => { aborts += 1 })
    return new Promise<GitHubWorkflowRunDetailResponse>(() => {})
  }
  startGitHubWorkflowRunDetail('viewer-a', rerunRow, track)
  startGitHubWorkflowRunDetail('viewer-a', rerunRow, track)
  startGitHubWorkflowRunDetail('viewer-a', rerunRow, track)
  await Promise.resolve()
  const rerun = githubWorkflowRunDetailResource.getSnapshot(identity)
  assert.equal(rerun.value, finished)
  assert.equal(rerun.pending, true)
  assert.equal(starts, 1)
  assert.equal(aborts, 0)
})

test('opening an uncached run shows its row until its jobs load', () => {
  githubWorkflowRunDetailResource.clear()
  const row = run({ status: 'in_progress', conclusion: null })
  const snapshot = opened(row)
  assert.equal(snapshot.value?.run, row)
  assert.equal(snapshot.value.jobs_not_read_yet, true)
  assert.equal(snapshot.pending, true)
})
