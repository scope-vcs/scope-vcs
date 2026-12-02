import assert from 'node:assert/strict'
import test from 'node:test'
import type { GitHubChecksResponse } from '../../api/types.generated'
import {
  followSavedRequirements,
  requiredCheckRows,
  requiredChecksStatus,
  requiredChecksSummary,
} from './repo-required-checks-model'

const checks: GitHubChecksResponse = {
  workflows: [],
  checks: [
    { name: 'lint', workflow_path: null, runs: { verdict: 'yes', reason: null }, required_on_github: false, reported_on_main: true },
    { name: 'CI / Test web', workflow_path: null, runs: { verdict: 'yes', reason: null }, required_on_github: false, reported_on_main: true },
    { name: 'release', workflow_path: null, runs: { verdict: 'no', reason: null }, required_on_github: false, reported_on_main: true },
  ],
}

test('a saved change elsewhere replaces an untouched selection and flags an edited one that differs', () => {
  const untouched = { source: ['lint'], names: ['lint'], conflict: false }
  assert.equal(followSavedRequirements(untouched, ['lint']), untouched)
  assert.deepEqual(followSavedRequirements(untouched, ['lint', 'release']), { source: ['lint', 'release'], names: ['lint', 'release'], conflict: false })
  const edited = { source: ['lint'], names: [], conflict: false }
  assert.deepEqual(followSavedRequirements(edited, ['lint', 'release']), { source: ['lint', 'release'], names: [], conflict: true })
  assert.deepEqual(followSavedRequirements({ source: ['lint'], names: ['release'], conflict: false }, ['release']), { source: ['release'], names: ['release'], conflict: false })
})

test('the checklist offers catalog, saved and drafted names, filtered by selection and a case-insensitive search', () => {
  const selection = { source: ['gone'], names: ['gone', 'CI / Test web', 'typed name'], conflict: false }
  const names = (query: string, filter: 'all' | 'selected') =>
    requiredCheckRows(checks, selection, query, filter).rows.map((row) => row.name)
  assert.deepEqual(names('', 'all'), ['lint', 'CI / Test web', 'release', 'gone', 'typed name'])
  assert.deepEqual(names('', 'selected'), ['CI / Test web', 'gone', 'typed name'])
  assert.deepEqual(names('  test ', 'all'), ['CI / Test web'])
  assert.deepEqual(names('lint', 'selected'), [])
  assert.equal(requiredCheckRows(checks, selection, 'nothing', 'all').total, 5)
  assert.deepEqual(requiredCheckRows(checks, selection, 'release', 'all').rows, [
    { name: 'release', selected: false, status: { text: 'Does not run on Scope requests', tone: 'warning' } },
  ])
  assert.equal(requiredCheckRows(null, selection, 'gone', 'all').rows[0]?.status, null)
})

test('the status line counts the selection, marks unsaved edits, and confirms a save that still holds', () => {
  assert.equal(requiredChecksStatus({ source: ['lint'], names: ['lint'], conflict: false }, null), '1 result selected')
  assert.equal(requiredChecksStatus({ source: ['lint'], names: [], conflict: false }, null), '0 results selected · unsaved changes')
  assert.equal(requiredChecksStatus({ source: ['lint'], names: ['lint'], conflict: false }, ['lint']), 'Requirements saved for future pushes.')
  assert.equal(requiredChecksStatus({ source: ['lint', 'x'], names: ['lint', 'x'], conflict: false }, ['lint']), '2 results selected')
})

test('the ledger shows the first requirement, how many more, and whether any will not report', () => {
  assert.deepEqual(requiredChecksSummary([], checks), { first: null, more: 0, warning: false })
  assert.deepEqual(requiredChecksSummary(['lint', 'CI / Test web'], checks), { first: 'lint', more: 1, warning: false })
  assert.deepEqual(requiredChecksSummary(['lint', 'release'], checks), { first: 'lint', more: 1, warning: true })
  assert.deepEqual(requiredChecksSummary(['missing'], checks), { first: 'missing', more: 0, warning: true })
  assert.deepEqual(requiredChecksSummary(['missing'], null), { first: 'missing', more: 0, warning: false })
})
