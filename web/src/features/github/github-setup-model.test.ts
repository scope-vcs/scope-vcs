import assert from 'node:assert/strict'
import test from 'node:test'
import { githubConnectionInput, githubImportInput, githubReturnPath } from './github-setup-model'

test('GitHub setup returns to the same repository or opens its connection settings directly', () => {
  const repo = { owner: 'acme', repo: 'docs' }
  const settings = '/acme/docs/settings?section=github'
  assert.equal(githubReturnPath('/acme/docs/runs', repo), '/acme/docs/runs')
  assert.equal(githubReturnPath('/acme/docs/settings', repo), settings)
  assert.equal(githubReturnPath('/acme/other/settings', repo), settings)
  assert.equal(githubReturnPath(null, repo), settings)
})

test('public sharing consent only authorizes the reviewed GitHub destination', () => {
  const reviewed = { id: 5, full_name: 'acme/docs', private: false, default_branch: 'main' }
  const other = { id: 6, full_name: 'acme/app', private: false, default_branch: 'main' }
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

  const choice = { approvedPublicId: reviewed.id, keepInSync: true, name: 'app', visibility: 'private' as const }
  assert.equal(githubImportInput(setup, other, choice), null)
  assert.equal(githubImportInput(setup, reviewed, choice)?.acknowledge_public, true)
  assert.equal(githubImportInput(setup, other, { ...choice, keepInSync: false })?.acknowledge_public, false)
  assert.equal(githubImportInput(setup, { ...reviewed, default_branch: 'master' }, choice), null)
})
