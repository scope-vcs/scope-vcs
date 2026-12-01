import assert from 'node:assert/strict'
import test from 'node:test'
import type { GitHubConnectionResponse } from '../../api/types.generated'
import { githubImportsSummary } from './repo-github-imports-model'

const github: GitHubConnectionResponse = {
  configured: true,
  connection: null,
  required_checks: [],
  review_bots: [],
  unlisted_review_bots: [],
  can_confirm_public: true,
  can_publish_main: true,
  run_import_count: 100,
  run_import: null,
  issue_import_default_view: null,
  issue_import: null,
}
const runImport = { run_count: 100, imported_count: 0, queued_at_unix: 1, finished_at_unix: null }
const issueImport = { view: 'private', imported_count: 0, already_imported_count: 0, skipped_issues: [], queued_at_unix: 1, finished_at_unix: null }

test('the imports summary names the run count and only imports still working or that gave up', () => {
  assert.deepEqual(githubImportsSummary(github), { runs: '100 recent runs', statuses: [] })
  assert.equal(githubImportsSummary({ ...github, run_import_count: 1 }).runs, '1 recent run')
  for (const [patch, statuses] of [
    [{ run_import: { ...runImport, state: 'running', error: null } }, [{ text: 'Importing runs', tone: 'muted' }]],
    [{ run_import: { ...runImport, state: 'queued', error: 'GitHub answered 502' } }, [{ text: 'Retrying run import', tone: 'muted' }]],
    [{ run_import: { ...runImport, state: 'succeeded', error: null } }, []],
    [
      {
        run_import: { ...runImport, state: 'failed', error: 'GitHub answered 403' },
        issue_import: { ...issueImport, state: 'queued', error: null },
      },
      [{ text: 'Run import failed', tone: 'danger' }, { text: 'Importing issues', tone: 'muted' }],
    ],
    [{ issue_import: { ...issueImport, state: 'running', error: 'GitHub answered 502' } }, [{ text: 'Retrying issue import', tone: 'muted' }]],
    [{ issue_import: { ...issueImport, state: 'failed', error: 'Missing issues (read)' } }, [{ text: 'Issue import failed', tone: 'danger' }]],
  ] as const) {
    assert.deepEqual(githubImportsSummary({ ...github, ...patch }).statuses, statuses)
  }
})
