import {
  parseCreateRepoInviteInput,
  parseRepoInviteInput,
  parseDeleteRepoMemberInput,
  parseUpdateRepoMemberInput,
  parseUpdateRepoMetadataInput,
} from '@/api/repo-inputs'
import { parseRepoParams } from '@/api/input-primitives'
import {
  createRepoInviteForRequest,
  createRepoInviteLinkForRequest,
  deleteRepoInviteForRequest,
  deleteRepoMemberForRequest,
  deleteRepoForRequest,
  sendRepoInviteEmailForRequest,
  updateRepoMemberForRequest,
  updateRepoMetadataForRequest,
} from '@/api/repo-settings'
import {
  confirmRepoGitHubPublicForRequest,
  disconnectRepoGitHubForRequest,
  setRepoGitHubMainPublicationForRequest,
  setRepoGitHubRequiredChecksForRequest,
  setRepoGitHubReviewBotsForRequest,
  setRepoGitHubReviewBotPullRequestsForRequest,
  setRepoGitHubReviewRequestCommentForRequest,
  setRepoGitHubRunImportCountForRequest,
  startRepoGitHubIssueImportForRequest,
  startRepoGitHubRunImportForRequest,
  testRepoGitHubConnectionForRequest,
} from '@/api/github'
import {
  parseSetRepoGitHubMainPublicationInput,
  parseSetRepoGitHubRequiredChecksInput,
  parseSetRepoGitHubReviewBotsInput,
  parseSetRepoGitHubReviewBotPullRequestsInput,
  parseSetRepoGitHubReviewRequestCommentInput,
  parseSetRepoGitHubRunImportCountInput,
  parseStartRepoGitHubIssueImportInput,
} from '@/api/github-inputs'
import { RepoSettingsPage, type SettingsSectionId } from '@/features/repo-detail/repo-settings-page'
import { RepoSettingsPending } from '@/features/repo-detail/repo-settings-pending'
import { RepoContentError } from '@/components/repo-content-error'
import { PageContent } from '@/components/page-header'
import { PageErrorAlert } from '@/components/page-error-alert'
import { Button } from '@/components/ui/button'
import { useCallback, useEffect } from 'react'
import { useRepoLayout, useRepoScope } from '@/features/repo-detail/repo-layout-context'
import {
  refreshWhenNextInviteExpires,
  repoSettingsResource,
  retainCollaborationResult,
  retainGitHubConnection,
} from '@/features/repo-detail/repo-settings-resource'
import type { CollaborationResult } from '@/features/repo-detail/repo-collaboration-results'
import type { RepoCiActions } from '@/features/repo-detail/repo-ci-section'
import type { RepoCollaborationActions } from '@/features/repo-detail/repo-members-section'
import type { GitHubConnectionResponse, RepositoryInviteResponse } from '@/api/types.generated'
import { useCachedResource } from '@/lib/use-cached-resource'
import { githubChecksVersion } from '@/features/repo-detail/repo-github-checks-model'
import { repoGitHubChecksResource } from '@/features/repo-detail/repo-github-checks-resource'
import { useHydrated } from '@/lib/use-hydrated'
import { createFileRoute, useLocation } from '@tanstack/react-router'
import { createServerFn } from '@tanstack/react-start'
import { setRepoGitHubMainSync } from './-github-import-actions'
import { loadRepoGitHubChecks, loadRepoSettingsData, startRepoGitHubAuthorization } from './-repo-settings-actions'

const testRepoGitHubConnection = createServerFn({ method: 'POST' })
  .validator(parseRepoParams)
  .handler(({ data }) => testRepoGitHubConnectionForRequest(data))

const disconnectRepoGitHub = createServerFn({ method: 'POST' })
  .validator(parseRepoParams)
  .handler(({ data }) => disconnectRepoGitHubForRequest(data))

const confirmRepoGitHubPublic = createServerFn({ method: 'POST' })
  .validator(parseRepoParams)
  .handler(({ data }) => confirmRepoGitHubPublicForRequest(data))

const setRepoGitHubMainPublication = createServerFn({ method: 'POST' })
  .validator(parseSetRepoGitHubMainPublicationInput)
  .handler(({ data }) => setRepoGitHubMainPublicationForRequest(data))

const setRepoGitHubRequiredChecks = createServerFn({ method: 'POST' })
  .validator(parseSetRepoGitHubRequiredChecksInput)
  .handler(({ data }) => setRepoGitHubRequiredChecksForRequest(data))

const setRepoGitHubReviewBots = createServerFn({ method: 'POST' })
  .validator(parseSetRepoGitHubReviewBotsInput)
  .handler(({ data }) => setRepoGitHubReviewBotsForRequest(data))

const setRepoGitHubRunImportCount = createServerFn({ method: 'POST' })
  .validator(parseSetRepoGitHubRunImportCountInput)
  .handler(({ data }) => setRepoGitHubRunImportCountForRequest(data))

const setRepoGitHubReviewBotPullRequests = createServerFn({ method: 'POST' })
  .validator(parseSetRepoGitHubReviewBotPullRequestsInput)
  .handler(({ data }) => setRepoGitHubReviewBotPullRequestsForRequest(data))

const setRepoGitHubReviewRequestComment = createServerFn({ method: 'POST' })
  .validator(parseSetRepoGitHubReviewRequestCommentInput)
  .handler(({ data }) => setRepoGitHubReviewRequestCommentForRequest(data))

const startRepoGitHubRunImport = createServerFn({ method: 'POST' })
  .validator(parseRepoParams)
  .handler(({ data }) => startRepoGitHubRunImportForRequest(data))

const startRepoGitHubIssueImport = createServerFn({ method: 'POST' })
  .validator(parseStartRepoGitHubIssueImportInput)
  .handler(({ data }) => startRepoGitHubIssueImportForRequest(data))

const deleteRepo = createServerFn({ method: 'POST' })
  .validator(parseRepoParams)
  .handler(({ data }) => deleteRepoForRequest(data))

const createRepoInvite = createServerFn({ method: 'POST' })
  .validator(parseCreateRepoInviteInput)
  .handler(({ data }) => createRepoInviteForRequest(data))

const updateRepoMember = createServerFn({ method: 'POST' })
  .validator(parseUpdateRepoMemberInput)
  .handler(({ data }) => updateRepoMemberForRequest(data))

const updateRepoMetadata = createServerFn({ method: 'POST' })
  .validator(parseUpdateRepoMetadataInput)
  .handler(({ data }) => updateRepoMetadataForRequest(data))

const deleteRepoMember = createServerFn({ method: 'POST' })
  .validator(parseDeleteRepoMemberInput)
  .handler(({ data }) => deleteRepoMemberForRequest(data))

const createRepoInviteLink = createServerFn({ method: 'POST' })
  .validator(parseRepoInviteInput)
  .handler(({ data }) => createRepoInviteLinkForRequest(data))

const sendRepoInviteEmail = createServerFn({ method: 'POST' })
  .validator(parseRepoInviteInput)
  .handler(({ data }) => sendRepoInviteEmailForRequest(data))

const deleteRepoInvite = createServerFn({ method: 'POST' })
  .validator(parseRepoInviteInput)
  .handler(({ data }) => deleteRepoInviteForRequest(data))

export const Route = createFileRoute('/$owner/$repo/settings')({
  validateSearch: (search: Record<string, unknown>): { section?: SettingsSectionId; visibility_id?: string; before?: string } => {
    const section = settingsSection(search.section)
    const selected = section === 'visibility' ? visibilityId(search.visibility_id) : undefined
    return {
      section,
      visibility_id: selected,
      before: section === 'visibility' && !selected ? visibilityId(search.before) : undefined,
    }
  },
  errorComponent: RepoContentError,
  pendingComponent: RepoSettingsPending,
  component: RepoSettingsRoute,
})

function visibilityId(value: unknown) {
  return typeof value === 'string' && /^vis_[a-zA-Z0-9_-]{1,124}$/.test(value.trim()) ? value.trim() : undefined
}

function settingsSection(value: unknown): SettingsSectionId | undefined {
  switch (value) {
    case 'ci': return 'github'
    case 'views':
    case 'visibility':
    case 'history':
    case 'people':
    case 'invite':
    case 'github':
    case 'appearance':
    case 'general':
      return value
    default: return undefined
  }
}

function RepoSettingsRoute() {
  const params = Route.useParams()
  const { section } = Route.useSearch()
  const navigate = Route.useNavigate()
  const { repo } = useRepoLayout()
  const hash = useLocation({ select: (location) => location.hash })
  const hydrated = useHydrated()
  const scope = useRepoScope(repo)
  const { owner, repo: repoName } = params
  const load = useCallback(
    (signal: AbortSignal) => loadRepoSettingsData({ owner, repo: repoName }, signal),
    [owner, repoName],
  )
  const resource = useCachedResource({
    identity: repo.access.actor === 'Public' ? null : scope,
    resource: repoSettingsResource,
    load,
    fallbackError: 'Repository settings could not be loaded.',
  })
  const settings = resource.value
  const github = settings?.github ?? null
  const checksVersion = githubChecksVersion(repo.content_version, github)
  const loadChecks = useCallback(
    (signal: AbortSignal) => loadRepoGitHubChecks({ owner, repo: repoName }, signal),
    [owner, repoName],
  )
  const githubChecks = useCachedResource({
    identity: checksVersion === null ? null : scope,
    resource: repoGitHubChecksResource,
    load: loadChecks,
    version: checksVersion ?? '',
    fallbackError: 'Checks could not be read from GitHub.',
  })

  const collaboration = settings?.collaboration ?? null
  useEffect(
    () => (scope ? refreshWhenNextInviteExpires(scope, collaboration) : undefined),
    [scope, collaboration],
  )

  async function retainResult<T>(
    mutation: Promise<T>,
    toChange: (value: T) => CollaborationResult,
  ) {
    const result = await mutation
    if (scope) retainCollaborationResult(scope, toChange(result))
    return result
  }

  async function retainGitHub(mutation: Promise<GitHubConnectionResponse>) {
    const github = await mutation
    if (scope) retainGitHubConnection(scope, github)
    return github
  }

  const retainInvite = (mutation: Promise<RepositoryInviteResponse>) =>
    retainResult(mutation, (invite) => ({ type: 'inviteUpdated', invite }))

  const ciActions: RepoCiActions = {
    confirmPublic: () => retainGitHub(confirmRepoGitHubPublic({ data: params })),
    disconnect: () => retainGitHub(disconnectRepoGitHub({ data: params })),
    setMainPublication: (enabled) => retainGitHub(setRepoGitHubMainPublication({ data: { ...params, enabled } })),
    setMainSync: (enabled) => retainGitHub(setRepoGitHubMainSync({ data: { ...params, enabled } })),
    setRequiredChecks: (names) => retainGitHub(setRepoGitHubRequiredChecks({ data: { ...params, names } })),
    setReviewBots: (bots) => retainGitHub(setRepoGitHubReviewBots({ data: { ...params, bots } })),
    setReviewBotPullRequests: (enabled) =>
      retainGitHub(setRepoGitHubReviewBotPullRequests({ data: { ...params, enabled } })),
    setReviewRequestComment: (comment) =>
      retainGitHub(setRepoGitHubReviewRequestComment({ data: { ...params, comment } })),
    setRunImportCount: (count) => retainGitHub(setRepoGitHubRunImportCount({ data: { ...params, count } })),
    startAuthorization: () => startRepoGitHubAuthorization(params),
    startIssueImport: (view) => retainGitHub(startRepoGitHubIssueImport({ data: { ...params, view } })),
    startRunImport: () => retainGitHub(startRepoGitHubRunImport({ data: params })),
    testConnection: () => testRepoGitHubConnection({ data: params }),
  }

  const collaborationActions: RepoCollaborationActions = {
    createInvite: (input) => retainInvite(createRepoInvite({ data: { ...input, ...params } })),
    createInviteLink: (invite_id) => createRepoInviteLink({ data: { ...params, invite_id } }),
    deleteInvite: (invite_id) => retainInvite(deleteRepoInvite({ data: { ...params, invite_id } })),
    sendInviteEmail: (invite_id) => retainInvite(sendRepoInviteEmail({ data: { ...params, invite_id } })),
    deleteMember: (member_user_id) => retainResult(
      deleteRepoMember({ data: { ...params, member_user_id } }),
      (member) => ({ type: 'memberRemoved', member }),
    ),
    updateMember: (member_user_id, permissions) => retainResult(
      updateRepoMember({ data: { ...params, member_user_id, permissions } }),
      (member) => ({ type: 'memberUpdated', member }),
    ),
  }

  return (
    <PageContent className="[--settings-label:clamp(10rem,19vw,12rem)] wrap-anywhere">
      {resource.error && (
        <>
          <PageErrorAlert title="Settings refresh failed">{resource.error}</PageErrorAlert>
          <Button className="mt-3" onClick={resource.retry} size="sm">Try again</Button>
        </>
      )}
      {!resource.error || settings ? (
        <RepoSettingsPage
          key={scope}
          section={section ?? (hydrated ? settingsSection(hash) : undefined) ?? 'views'}
          closeInvite={() => void navigate({ search: { section: 'people' }, replace: true, resetScroll: false })}
          ciActions={ciActions}
          collaboration={collaboration}
          collaborationActions={collaborationActions}
          collaborationLoading={!settings}
          deleteRepo={(data) => deleteRepo({ data })}
          github={github}
          githubChecks={githubChecks}
          params={params}
          updateMetadata={(metadata) => updateRepoMetadata({ data: { ...params, ...metadata } })}
        />
      ) : null}
    </PageContent>
  )
}
