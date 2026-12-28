import assert from 'node:assert/strict'
import test from 'node:test'
import { githubCheckStatus } from './repo-github-checks-model'

test('a required check is not called missing when the list is incomplete', () => {
  assert.equal(githubCheckStatus(undefined, false).tone, 'warning')
  const required = { name: 'test', workflow_path: null, runs: null, required_on_github: true, reported_on_main: false }
  assert.equal(githubCheckStatus(required, false).tone, 'warning')
  for (const check of [undefined, required, { ...required, reported_on_main: true }]) {
    const unknown = githubCheckStatus(check, true)
    assert.equal(unknown.tone, 'muted')
    assert.match(unknown.text, /incomplete/)
  }
})
