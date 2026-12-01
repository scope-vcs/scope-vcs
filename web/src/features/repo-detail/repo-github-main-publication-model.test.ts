import assert from 'node:assert/strict'
import test from 'node:test'
import type {
  GitHubConnectionDetailsResponse,
  GitHubConnectionResponse,
  GitHubMainPublicationResponse,
} from '../../api/types.generated'
import {
  MAIN_PUBLICATION_NOT_ALLOWED,
  MAIN_PUBLICATION_UNCONFIRMED,
  githubMainPublicationView,
} from './repo-github-main-publication-model'

const COMMIT = 'abcdef0123456789abcdef0123456789abcdef01'

function github(
  publication: Partial<GitHubMainPublicationResponse>,
  connection: Partial<GitHubConnectionDetailsResponse> = {},
  can_publish_main = true,
): GitHubConnectionResponse {
  return {
    configured: true,
    connection: {
      github_full_name: 'octo/checks',
      github_url: 'https://github.com/octo/checks',
      connected_by: null,
      connected_at_unix: 1_767_225_600,
      disconnected: null,
      public_on_github: false,
      public_confirmed: true,
      open_review_bot_pull_requests: false,
      review_request_comment: null,
      main_publication: { enabled: false, latest: null, ...publication },
      ...connection,
    },
    required_checks: [],
    review_bots: [], unlisted_review_bots: [],
    can_confirm_public: true,
    can_publish_main,
   
    run_import_count: 50,
    run_import: null, issue_import_default_view: null, issue_import: null,
  }
}

test('only a connected repository offers main publication', () => {
  assert.equal(githubMainPublicationView({ ...github({}), configured: false }), null)
  assert.equal(githubMainPublicationView({ ...github({}), connection: null }), null)
  assert.equal(
    githubMainPublicationView(
      github({}, { disconnected: { reason: 'app_uninstalled', at_unix: 1_767_312_000 } }),
    ),
    null,
  )
})

test('a switch that cannot turn on says why: the viewer may not publish, or the repository is public and unconfirmed', () => {
  assert.deepEqual(githubMainPublicationView(github({})), {
    enabled: false,
    blockedReason: null,
    summary: { commit: null, text: 'Off', failed: false },
    attempt: null,
  })
  assert.deepEqual(githubMainPublicationView(github({ enabled: true }))?.summary, { commit: null, text: 'On', failed: false })
  const unconfirmed = { public_on_github: true, public_confirmed: false }
  assert.equal(githubMainPublicationView(github({}, {}, false))?.blockedReason, MAIN_PUBLICATION_NOT_ALLOWED)
  assert.equal(githubMainPublicationView(github({}, unconfirmed))?.blockedReason, MAIN_PUBLICATION_UNCONFIRMED)
  assert.equal(githubMainPublicationView(github({}, unconfirmed, false))?.blockedReason, MAIN_PUBLICATION_NOT_ALLOWED)
  assert.equal(githubMainPublicationView(github({ enabled: true }, unconfirmed, false))?.blockedReason, null)
})

test('a push that will retry shows its last error quietly, and only a push that gave up reads as an error', () => {
  const latest = (state: 'queued' | 'running' | 'succeeded' | 'failed', error: string | null = null, enabled = true) =>
    githubMainPublicationView(
      github({ enabled, latest: { state, commit_oid: COMMIT, error, updated_at_unix: 1_767_225_600 } }),
    )
  assert.deepEqual(latest('queued'), {
    enabled: true,
    blockedReason: null,
    summary: { commit: 'abcdef0', text: 'Publishing', failed: false },
    attempt: null,
  })
  for (const state of ['queued', 'running'] as const) {
    assert.deepEqual(latest(state, 'GitHub answered 502'), {
      enabled: true,
      blockedReason: null,
      summary: { commit: 'abcdef0', text: 'Publishing', failed: false },
      attempt: { text: 'The last attempt failed: GitHub answered 502', failed: false },
    })
  }
  assert.deepEqual(latest('succeeded')?.summary, { commit: 'abcdef0', text: 'Jan 1', failed: false })
  assert.deepEqual(latest('succeeded', null, false)?.summary, { commit: 'abcdef0', text: 'Jan 1', failed: false })
  assert.deepEqual(latest('failed', 'GitHub main has commits Scope does not have.'), {
    enabled: true,
    blockedReason: null,
    summary: { commit: 'abcdef0', text: 'Failed', failed: true },
    attempt: { text: 'GitHub main has commits Scope does not have.', failed: true },
  })
})
