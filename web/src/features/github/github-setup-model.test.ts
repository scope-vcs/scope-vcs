import assert from 'node:assert/strict'
import test from 'node:test'
import { githubConnectionInput } from './github-setup-model'

test('public sharing consent only authorizes the reviewed GitHub destination', () => {
  const reviewed = { id: 5, full_name: 'acme/docs', private: false }
  const other = { id: 6, full_name: 'acme/app', private: false }
  const setup = {
    owner_handle: 'acme', repo_name: 'sample', grant: 'grant', install_url: '', run_import_count: 0,
    repositories: [reviewed, other],
  }

  assert.equal(githubConnectionInput(setup, other, reviewed.id, 0), null)
  assert.equal(githubConnectionInput(setup, reviewed, null, 0), null)
  const approved = githubConnectionInput(setup, reviewed, reviewed.id, 0)
  assert.ok(approved)
  assert.equal(approved.github_repository_id, reviewed.id)
  assert.equal(approved.acknowledge_public, true)

  const privateChoice = githubConnectionInput(setup, { ...other, private: true }, reviewed.id, 0)
  assert.equal(privateChoice?.acknowledge_public, false)
})
