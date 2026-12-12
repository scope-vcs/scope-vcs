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
import { RepoSettingsPage } from '@/features/repo-detail/repo-settings-page'
import { VisibilityLogSection } from '@/features/repo-detail/visibility-log-section'
import { RepositoryDependencySection } from '@/features/repo-detail/repository-dependency-check'
import { RepoSettingsPending } from '@/features/repo-detail/repo-settings-pending'
import { RepoContentError } from '@/components/repo-content-error'
import { WorkbenchBar, WorkbenchBody, WorkbenchPane } from '@/components/page-header'
import { PageErrorAlert } from '@/components/page-error-alert'
import { Button } from '@/components/ui/button'
import { useAuth } from '@clerk/tanstack-react-start'
import { useCallback, useEffect } from 'react'
import { useRepoLayout, useRepoViews } from '@/features/repo-detail/repo-layout-context'
import { repoResourceScope } from '@/features/repo-detail/repo-resource-scope'
import {
  refreshWhenNextInviteExpires,
  repoSettingsResource,
  retainCollaborationResult,
  retainGitHubConnection,
} from '@/features/repo-detail/repo-settings-resource'
import type { CollaborationResult } from '@/features/repo-detail/repo-collaboration-results'
import { useCachedResource } from '@/lib/use-cached-resource'
import { githubChecksVersion } from '@/features/repo-detail/repo-github-checks-model'
import { repoGitHubChecksResource } from '@/features/repo-detail/repo-github-checks-resource'
import { createFileRoute } from '@tanstack/react-router'
import { createServerFn } from '@tanstack/react-start'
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
  errorComponent: RepoContentError,
  pendingComponent: RepoSettingsPending,
  component: RepoSettingsRoute,
})

function RepoSettingsRoute() {
  const params = Route.useParams()
  const { repo } = useRepoLayout()
  const views = useRepoViews()
  const { isLoaded, userId } = useAuth()
  const scope = isLoaded ? repoResourceScope(repo, userId ?? null) : null
  const { owner, repo: repoName } = params
  const load = useCallback(
    (signal: AbortSignal) => loadRepoSettingsData({ owner, repo: repoName }, signal),
    [owner, repoName],
  )
  const resource = useCachedResource({
    identity: scope,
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

  return (
    <WorkbenchPane>
      <WorkbenchBar title="Settings" />
      <WorkbenchBody>
        {resource.error && (
          <>
            <PageErrorAlert title="Settings refresh failed">{resource.error}</PageErrorAlert>
            <Button className="mt-3" onClick={resource.retry} size="sm">Try again</Button>
          </>
        )}
        {!resource.error || settings ? (
          <RepoSettingsPage
            key={scope}
            dependencyCheck={<RepositoryDependencySection params={params} repo={repo} />}
            visibilityLog={views.full && <VisibilityLogSection params={params} view={views.full} />}
            createInvite={(data) => retainResult(
              createRepoInvite({ data }),
              (invite) => ({ type: 'inviteUpdated', invite }),
            )}
            createInviteLink={(data) => createRepoInviteLink({ data })}
            sendInviteEmail={(data) => retainResult(
              sendRepoInviteEmail({ data }),
              (invite) => ({ type: 'inviteUpdated', invite }),
            )}
            deleteInvite={(data) => retainResult(
              deleteRepoInvite({ data }),
              (invite) => ({ type: 'inviteUpdated', invite }),
            )}
            deleteRepo={(data) => deleteRepo({ data })}
            confirmPublicGitHub={async (data) => {
              const github = await confirmRepoGitHubPublic({ data })
              if (scope) retainGitHubConnection(scope, github)
              return github
            }}
            disconnectGitHub={async (data) => {
              const github = await disconnectRepoGitHub({ data })
              if (scope) retainGitHubConnection(scope, github)
              return github
            }}
            github={github}
            githubChecks={githubChecks}
            setGitHubMainPublication={async (data) => {
              const github = await setRepoGitHubMainPublication({ data })
              if (scope) retainGitHubConnection(scope, github)
              return github
            }}
            setGitHubRequiredChecks={async (data) => {
              const github = await setRepoGitHubRequiredChecks({ data })
              if (scope) retainGitHubConnection(scope, github)
              return github
            }}
            setGitHubReviewBots={async (data) => {
              const github = await setRepoGitHubReviewBots({ data })
              if (scope) retainGitHubConnection(scope, github)
              return github
            }}
            setGitHubRunImportCount={async (data) => {
              const github = await setRepoGitHubRunImportCount({ data })
              if (scope) retainGitHubConnection(scope, github)
              return github
            }}
            setGitHubReviewBotPullRequests={async (data) => {
              const github = await setRepoGitHubReviewBotPullRequests({ data })
              if (scope) retainGitHubConnection(scope, github)
              return github
            }}
            setGitHubReviewRequestComment={async (data) => {
              const github = await setRepoGitHubReviewRequestComment({ data })
              if (scope) retainGitHubConnection(scope, github)
              return github
            }}
            startGitHubAuthorization={startRepoGitHubAuthorization}
            startGitHubIssueImport={async (data) => {
              const github = await startRepoGitHubIssueImport({ data })
              if (scope) retainGitHubConnection(scope, github)
              return github
            }}
            startGitHubRunImport={async (data) => {
              const github = await startRepoGitHubRunImport({ data })
              if (scope) retainGitHubConnection(scope, github)
              return github
            }}
            testGitHubConnection={(data) => testRepoGitHubConnection({ data })}
            deleteMember={(data) => retainResult(
              deleteRepoMember({ data }),
              (member) => ({ type: 'memberRemoved', member }),
            )}
            collaboration={collaboration}
            collaborationLoading={!settings}
            params={params}
            updateMember={(data) => retainResult(
              updateRepoMember({ data }),
              (member) => ({ type: 'memberUpdated', member }),
            )}
            updateMetadata={(data) => updateRepoMetadata({ data })}
          />
        ) : null}
      </WorkbenchBody>
    </WorkbenchPane>
  )
}
