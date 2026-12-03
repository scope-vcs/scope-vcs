import { useState } from 'react'
import { createRoot } from 'react-dom/client'
import { createRootRoute, createRouter, RouterProvider } from '@tanstack/react-router'
import { RepoSettingsPage } from '@/features/repo-detail/repo-settings-page'
import { RepoLayoutProvider } from '@/features/repo-detail/repo-layout-context'
import { RepoCloneDropdown } from '@/features/repo-detail/repo-clone-dropdown'
import { CliSessionList } from '@/features/account/cli-session-list'
import { usePendingActions } from '@/lib/use-pending-actions'
import { useCachedResource } from '@/lib/use-cached-resource'
import { repoSettingsResource, retainCollaborationResult, retainGitHubConnection } from '@/features/repo-detail/repo-settings-resource'
import { repoGitHubChecksResource } from '@/features/repo-detail/repo-github-checks-resource'
import type { GitHubChecksResponse, GitHubConnectionResponse } from '@/api/types.generated'
import type { RepoSummary, RepoLiveState, RepoMember, CliSession } from '@/api/types'
import { WorkspaceFixture } from './workspace'
import { ChangesResourceFixture, CoalescedResourceFixture } from './changes-resource'
import '../shared/styles.css'

const initial = {
  id: 'owner/demo', owner_handle: 'owner', name: 'demo', lifecycle_state: 'Ready',
  description: 'Original description', website_url: '', change_version: 0, content_version: 0,
  zones: ['public', 'private'], views: [{ id: 'public', name: 'Public', zones: ['public'], readers: 'anyone' as const }, { id: 'private', name: 'Private', zones: 'all' as const, readers: 'assigned' as const }],
  access: { actor: 'Owner', view: 'private', can_manage_members: true },
} as RepoSummary
const members = ['alice', 'bob'].map((name) => ({
  user_id: name, handle: name, email: `${name}@example.com`,
  permissions: { can_push: false, can_change_file_visibility: false, view: 'private' },
  created_at_unix: 1, updated_at_unix: 1,
})) as RepoMember[]
const sessions = ['session-a', 'session-b'].map((id) => ({ id, label: id, created_at_unix: 1, expires_at_unix: 100 })) as CliSession[]
const resolvers = new Map<string, (error?: string) => void>()
const calls: unknown[] = []
Object.assign(window, {
  finishAction: (key: string, error?: string) => resolvers.get(key)?.(error),
  calls,
  fixtureGitHub: () => repoSettingsResource.peek(settingsScope)?.github,
  setFixtureGitHub: setGitHub,
})
function hold(key: string) {
  return new Promise<void>((resolve, reject) => resolvers.set(key, (error) => {
    if (error) reject(new Error(error))
    else resolve()
  }))
}
const subscribe = () => () => {}
const settingsScope = 'fixture-owner'
const githubConnection = {
  github_full_name: 'octo/demo', github_url: 'https://github.com/octo/demo',
  connected_by: { id: 'owner', handle: 'owner' }, connected_at_unix: 1_767_225_600, disconnected: null,
  public_on_github: false, public_confirmed: true,
  open_review_bot_pull_requests: false, review_request_comment: null,
  main_publication: { enabled: false, latest: null },
}
repoSettingsResource.write(settingsScope, {
  collaboration: { members, invites: [] },
  github: { configured: true, connection: githubConnection, required_checks: ['ci / test'], review_bots: [], unlisted_review_bots: [], can_confirm_public: true, can_publish_main: true, run_import_count: 50, run_import: null, issue_import_default_view: 'private', issue_import: null },
})
const loadSettings = () => new Promise<{ collaboration: null; github: null }>(() => {})
const longCheckName = 'test / unit and integration on every supported platform'
repoGitHubChecksResource.write(settingsScope, {
  workflows: [
    { path: '.github/workflows/ci.yml', name: 'CI', runs: { verdict: 'yes', reason: null }, triggers: ['pull_request', 'push'], runtime_named_jobs: [] },
    ...['release.yml', 'nightly-backup.yml'].map((file) => ({
      path: `.github/workflows/${file}`, name: file,
      runs: { verdict: 'no' as const, reason: "No trigger for Scope's request branches. Add a push trigger for `scope/**`." },
      triggers: ['schedule', 'workflow_dispatch'], runtime_named_jobs: [],
    })),
  ],
  checks: [
    { name: 'lint', workflow_path: '.github/workflows/ci.yml', runs: { verdict: 'yes', reason: null }, required_on_github: false, reported_on_main: true },
    {
      name: longCheckName, workflow_path: '.github/workflows/ci.yml',
      runs: { verdict: 'maybe', reason: 'Runs only when its condition holds.' }, required_on_github: true, reported_on_main: false,
    },
  ],
})
const loadChecks = () => new Promise<GitHubChecksResponse>(() => {})
function setGitHub(github: GitHubConnectionResponse) {
  const current = repoSettingsResource.peek(settingsScope)
  if (current) repoSettingsResource.write(settingsScope, { ...current, github })
}

function App() {
  const [repo, setRepo] = useState(initial)
  const { pending, run } = usePendingActions()
  const settings = useCachedResource({ identity: settingsScope, resource: repoSettingsResource, load: loadSettings, fallbackError: 'Settings unavailable' })
  const githubChecks = useCachedResource({ identity: settingsScope, resource: repoGitHubChecksResource, load: loadChecks, fallbackError: 'Checks unavailable' })
  return <main className="mx-auto max-w-5xl p-4">
    <div className="mb-6 flex flex-wrap gap-4">
      <button onClick={() => setRepo({ ...repo, description: 'Changed elsewhere', website_url: 'https://example.com' })}>Remote metadata update</button>
      <RepoCloneDropdown cloneRemoteUrl="https://example.com/owner/demo.git" repo={repo} />
      <button>After clone</button>
      <button onClick={() => setRepo({ ...initial, id: 'owner/other', name: 'other', description: 'Other repository description' })}>Other repository settings</button>
      <button onClick={() => setGitHub({
        configured: true,
        connection: { ...githubConnection, disconnected: { reason: 'app_uninstalled', at_unix: 1_767_312_000 } },
        required_checks: ['ci / test'], review_bots: [], unlisted_review_bots: [],
        can_confirm_public: true,
        can_publish_main: true,
        run_import_count: 50,
        run_import: null, issue_import_default_view: null, issue_import: null,
      })}>GitHub uninstalled elsewhere</button>
    </div>
    <RepoLayoutProvider live={{ repo } as RepoLiveState} subscribe={subscribe} summaryIdentity="fixture">
      <RepoSettingsPage
        params={{ owner: repo.owner_handle, repo: repo.name }} collaboration={settings.value?.collaboration ?? null}
        collaborationLoading={!settings.value}
        createInvite={async (input) => {
          calls.push(input)
          const invite = {
            id: 'new-invite', invited_email: input.email, permissions: input.permissions, state: 'Pending' as const,
            expires_at_unix: 1_900_000_000, email: { state: 'sent' as const, requested_at_unix: 1 },
          }
          retainCollaborationResult(settingsScope, { type: 'inviteUpdated', invite })
          return invite
        }}
        createInviteLink={async () => ({ invite_url: 'https://example.com/invites/new-token' })}
        sendInviteEmail={async () => { throw new Error('unused') }}
        deleteInvite={async () => { throw new Error('unused') }}
        deleteMember={async () => { throw new Error('unused') }}
        deleteRepo={async () => { throw new Error('Deletion denied by fixture') }}
        github={settings.value?.github ?? null}
        githubChecks={githubChecks}
        disconnectGitHub={async (params) => {
          calls.push({ disconnectGitHub: params })
          await hold('disconnect-github')
          const github = { configured: true, connection: null, required_checks: [], review_bots: [], unlisted_review_bots: [], can_confirm_public: true, can_publish_main: true, run_import_count: 50, run_import: null, issue_import_default_view: null, issue_import: null }
          retainGitHubConnection(settingsScope, github)
          return github
        }}
        confirmPublicGitHub={async (params) => {
          calls.push({ confirmPublicGitHub: params })
          const current = repoSettingsResource.peek(settingsScope)!.github!
          const github = { ...current, connection: { ...current.connection!, public_confirmed: true } }
          retainGitHubConnection(settingsScope, github)
          return github
        }}
        setGitHubMainPublication={async (input) => {
          calls.push({ setGitHubMainPublication: input.enabled })
          await hold('main-publication')
          const current = repoSettingsResource.peek(settingsScope)!.github!
          const connection = current.connection!
          const github = {
            ...current,
            connection: {
              ...connection,
              main_publication: {
                enabled: input.enabled,
                latest: input.enabled
                  ? { state: 'queued' as const, commit_oid: 'abcdef1234567890abcdef1234567890abcdef12', error: null, updated_at_unix: 1_767_225_600 }
                  : connection.main_publication.latest,
              },
            },
          }
          retainGitHubConnection(settingsScope, github)
          return github
        }}
        setGitHubRequiredChecks={async (input) => {
          calls.push({ setGitHubRequiredChecks: input.names })
          await hold('required-checks')
          const current = repoSettingsResource.peek(settingsScope)!.github!
          const github = { ...current, required_checks: input.names }
          retainGitHubConnection(settingsScope, github)
          return github
        }}
        setGitHubReviewBots={async (input) => {
          calls.push({ setGitHubReviewBots: input.bots })
          await hold('review-bots')
          const current = repoSettingsResource.peek(settingsScope)!.github!
          const listed = new Set(input.bots.map((bot) => bot.login.toLowerCase()))
          const github = {
            ...current,
            review_bots: input.bots,
            unlisted_review_bots: current.unlisted_review_bots.filter((bot) => !listed.has(bot.login.toLowerCase())),
          }
          retainGitHubConnection(settingsScope, github)
          return github
        }}
        setGitHubRunImportCount={async (input) => {
          calls.push({ setGitHubRunImportCount: input.count })
          await hold('run-import-count')
          const current = repoSettingsResource.peek(settingsScope)!.github!
          const github = { ...current, run_import_count: input.count }
          retainGitHubConnection(settingsScope, github)
          return github
        }}
        setGitHubReviewBotPullRequests={async (input) => {
          calls.push({ setGitHubReviewBotPullRequests: input.enabled })
          await hold('review-bot-pull-requests')
          const current = repoSettingsResource.peek(settingsScope)!.github!
          const github = { ...current, connection: { ...current.connection!, open_review_bot_pull_requests: input.enabled } }
          retainGitHubConnection(settingsScope, github)
          return github
        }}
        setGitHubReviewRequestComment={async (input) => {
          calls.push({ setGitHubReviewRequestComment: input.comment })
          await hold('review-request-comment')
          const current = repoSettingsResource.peek(settingsScope)!.github!
          const comment = input.comment.trim() || null
          const github = { ...current, connection: { ...current.connection!, review_request_comment: comment } }
          retainGitHubConnection(settingsScope, github)
          return github
        }}
        startGitHubIssueImport={async (input) => {
          calls.push({ startGitHubIssueImport: input.view })
          await hold('issue-import')
          const github = {
            ...repoSettingsResource.peek(settingsScope)!.github!,
            issue_import: {
              state: 'queued' as const, view: input.view, imported_count: 0, already_imported_count: 0,
              skipped_count: 0, error: null, queued_at_unix: 3, finished_at_unix: null,
            },
          }
          retainGitHubConnection(settingsScope, github)
          return github
        }}
        startGitHubRunImport={async (params) => {
          calls.push({ startGitHubRunImport: params })
          await hold('run-import')
          const current = repoSettingsResource.peek(settingsScope)!.github!
          const github = {
            ...current,
            run_import: {
              state: 'queued' as const, run_count: current.run_import_count, imported_count: 0,
              error: null, queued_at_unix: 3, finished_at_unix: null,
            },
          }
          retainGitHubConnection(settingsScope, github)
          return github
        }}
        startGitHubAuthorization={async (params) => {
          calls.push({ startGitHubAuthorization: params })
          return { authorize_url: '#github-authorize' }
        }}
        testGitHubConnection={async (params) => {
          calls.push({ testGitHubConnection: params })
          await hold('connection-test')
          return {
            results: [
              { step: 'installation', passed: true, message: 'The Scope GitHub App is installed.' },
              { step: 'repository', passed: true, message: 'Scope can reach octo/demo.' },
              {
                step: 'permissions', passed: false,
                message: "The Scope GitHub App is missing checks (read). Accept its requested permissions in GitHub's installation settings.",
              },
            ],
          }
        }}
        updateMember={async (input) => {
          calls.push(input)
          await hold(input.member_user_id)
          const member = { ...members.find((member) => member.user_id === input.member_user_id)!, permissions: input.permissions }
          retainCollaborationResult(settingsScope, { type: 'memberUpdated', member })
          return member
        }}
        updateMetadata={async (metadata) => { calls.push(metadata); return { ...repo, ...metadata } }}
      />
    </RepoLayoutProvider>
    <h2>CLI sessions</h2>
    <button disabled={pending.has('grant')} onClick={() => void run('grant', () => hold('grant'))}>Create login command</button>
    <CliSessionList sessions={sessions} pending={pending} formatTime={String}
      revokeSession={(id) => void run(id, () => hold(id))} />
    <WorkspaceFixture />
    <ChangesResourceFixture />
    <CoalescedResourceFixture />
  </main>
}
let loads = 0
const root = createRootRoute({ component: App, loader: () => ++loads === 1 ? {} : new Promise(() => {}) })
const router = createRouter({ routeTree: root })
createRoot(document.getElementById('root')!).render(<RouterProvider router={router} />)
