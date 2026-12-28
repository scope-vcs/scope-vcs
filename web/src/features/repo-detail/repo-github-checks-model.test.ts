import assert from 'node:assert/strict'
import test from 'node:test'
import { githubCheckStatus } from './repo-github-checks-model'

test('a required check is not called missing when the list is incomplete', () => {
  assert.equal(githubCheckStatus(undefined, false).tone, 'warning')
  const unknown = githubCheckStatus(undefined, true)
  assert.equal(unknown.tone, 'muted')
  assert.match(unknown.text, /incomplete/)
})
