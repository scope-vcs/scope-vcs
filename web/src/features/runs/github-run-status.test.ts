import assert from 'node:assert/strict'
import test from 'node:test'
import { githubRunResult } from './github-run-status'
import { runJobTallies } from './run-job-tree-model'

test('cancelled and neutral jobs do not inflate the passed or failed totals', () => {
  const jobs = (['cancelled', 'neutral', 'success', 'failure'] as const)
    .map((conclusion) => githubRunResult('completed', conclusion))
  const totals = runJobTallies(jobs)
  assert.equal(totals.find(({ tone }) => tone === 'success')?.count, 1)
  assert.equal(totals.find(({ tone }) => tone === 'danger')?.count, 1)
})
