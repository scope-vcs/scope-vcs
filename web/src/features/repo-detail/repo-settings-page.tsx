import type {
  CreateRepoInviteInput,
  RepoInviteInput,
  DeleteRepoMemberInput,
  RepoParams,
  SetRepoGitHubMainPublicationInput,
  SetRepoGitHubRequiredChecksInput,
  SetRepoGitHubReviewBotsInput,
  SetRepoGitHubReviewBotPullRequestsInput,
  SetRepoGitHubReviewRequestCommentInput,
  SetRepoGitHubRunImportCountInput,
  StartRepoGitHubIssueImportInput,
  UpdateRepoMemberInput,
  UpdateRepoMetadataInput,
} from '@/api/types'
import type {
  DeleteRepoResponse,
  GitHubChecksResponse,
  GitHubConnectionResponse,
  GitHubConnectionTestResponse,
  GitHubAuthorizeResponse,
  RepositoryCollaborationResponse,
  RepositoryInviteLinkResponse,
  RepositoryInviteResponse,
  RepositoryMemberResponse,
  RepoSummaryResponse,
} from '@/api/types.generated'
import { PageErrorAlert } from '@/components/page-error-alert'
import { SectionRow, SectionRows } from '@/components/section-rows'
import { TypedConfirmationDialog } from '@/components/typed-confirmation-dialog'
import { storeHomeFlash } from '@/lib/home-flash'
import { resourceErrorMessage, type CachedResource } from '@/lib/use-cached-resource'
import { ShieldCheck } from 'lucide-react'
import { useNavigate, useRouter } from '@tanstack/react-router'
import { useReducer, useState, type ReactNode } from 'react'
import { RepositoryMembersSection } from './repo-members-section'
import { MemberAccessSummary } from './repo-member-permissions'
import { RepoCiSection } from './repo-ci-section'
import { RepositoryMetadataForm } from './repository-metadata-form'
import { AccessSection, DangerZoneSection } from './repo-settings-sections'
import { useRepoLayout, useRepoSummaryRetention, useRepoViews } from './repo-layout-context'
import { RepositoryViewsSection } from './repo-views-section'

export function RepoSettingsPage({
  createInvite,
  createInviteLink,
  deleteInvite,
  sendInviteEmail,
  deleteMember,
  collaboration,
  dependencyCheck,
  collaborationLoading,
  deleteRepo,
  confirmPublicGitHub,
  disconnectGitHub,
  github,
  githubChecks,
  params,
  setGitHubMainPublication,
  setGitHubRequiredChecks,
  setGitHubReviewBots,
  setGitHubReviewBotPullRequests,
  setGitHubReviewRequestComment,
  setGitHubRunImportCount,
  startGitHubAuthorization,
  startGitHubIssueImport,
  startGitHubRunImport,
  testGitHubConnection,
  updateMember,
  updateMetadata,
  visibilityLog,
}: {
  createInvite: (
    input: CreateRepoInviteInput,
  ) => Promise<RepositoryInviteResponse>
  createInviteLink: (input: RepoInviteInput) => Promise<RepositoryInviteLinkResponse>
  deleteInvite: (input: RepoInviteInput) => Promise<RepositoryInviteResponse>
  sendInviteEmail: (input: RepoInviteInput) => Promise<RepositoryInviteResponse>
  deleteMember: (input: DeleteRepoMemberInput) => Promise<RepositoryMemberResponse>
  collaboration: RepositoryCollaborationResponse | null
  dependencyCheck?: ReactNode
  collaborationLoading: boolean
  deleteRepo: (params: RepoParams) => Promise<DeleteRepoResponse>
  confirmPublicGitHub: (params: RepoParams) => Promise<GitHubConnectionResponse>
  disconnectGitHub: (params: RepoParams) => Promise<GitHubConnectionResponse>
  github: GitHubConnectionResponse | null
  githubChecks: CachedResource<GitHubChecksResponse>
  params: RepoParams
  setGitHubMainPublication: (
    input: SetRepoGitHubMainPublicationInput,
  ) => Promise<GitHubConnectionResponse>
  setGitHubRequiredChecks: (
    input: SetRepoGitHubRequiredChecksInput,
  ) => Promise<GitHubConnectionResponse>
  setGitHubReviewBots: (
    input: SetRepoGitHubReviewBotsInput,
  ) => Promise<GitHubConnectionResponse>
  setGitHubReviewBotPullRequests: (
    input: SetRepoGitHubReviewBotPullRequestsInput,
  ) => Promise<GitHubConnectionResponse>
  setGitHubReviewRequestComment: (
    input: SetRepoGitHubReviewRequestCommentInput,
  ) => Promise<GitHubConnectionResponse>
  setGitHubRunImportCount: (
    input: SetRepoGitHubRunImportCountInput,
  ) => Promise<GitHubConnectionResponse>
  startGitHubAuthorization: (params: RepoParams) => Promise<GitHubAuthorizeResponse>
  startGitHubIssueImport: (
    input: StartRepoGitHubIssueImportInput,
  ) => Promise<GitHubConnectionResponse>
  startGitHubRunImport: (params: RepoParams) => Promise<GitHubConnectionResponse>
  testGitHubConnection: (params: RepoParams) => Promise<GitHubConnectionTestResponse>
  updateMember: (input: UpdateRepoMemberInput) => Promise<RepositoryMemberResponse>
  updateMetadata: (input: UpdateRepoMetadataInput) => Promise<RepoSummaryResponse>
  visibilityLog?: ReactNode
}) {
  const navigate = useNavigate()
  const router = useRouter()
  const { repo } = useRepoLayout()
  const summary = useRepoSummaryRetention()
  const views = useRepoViews()
  const readsFullView = views.full !== null && views.mayRead(repo.access.view, views.full)
  const [state, dispatch] = useReducer(
    repoSettingsPageReducer,
    initialRepoSettingsPageState,
  )
  const { deleteError, deleteTarget } = state
  const [refreshError, setRefreshError] = useState<string | null>(null)

  async function mutateAndRefresh<T>(mutation: Promise<T>) {
    setRefreshError(null)
    return mutateSettings(mutation, () => {
      summary.refresh()
      return router.invalidate()
    }, () => {
      setRefreshError('Your change was saved, but the updated settings could not be loaded. Refresh to try again.')
    })
  }

  async function deleteRepository(target: RepoSummaryResponse) {
    dispatch({ repo: target, type: 'deleteStarted' })
    try {
      await deleteRepo({
        owner: target.owner_handle,
        repo: target.name,
      })
      storeHomeFlash(`${target.id} deleted.`)
      await navigate({ to: '/' })
      summary.forget()
      void router.invalidate().catch(() => undefined)
    } catch (error) {
      dispatch({
        message: resourceErrorMessage(error, 'Repository deletion failed.'),
        type: 'deleteFailed',
      })
      throw error
    }
  }

  async function createMemberInvite(input: CreateRepoInviteInput) {
    return mutateAndRefresh(createInvite(input))
  }

  async function updateRepositoryMember(input: UpdateRepoMemberInput) {
    return mutateAndRefresh(updateMember(input))
  }

  async function removeRepositoryMember(memberUserId: string) {
    return mutateAndRefresh(
      deleteMember({ ...params, member_user_id: memberUserId }),
    )
  }

  async function removeRepositoryInvite(inviteId: string) {
    return mutateAndRefresh(deleteInvite({ ...params, invite_id: inviteId }))
  }

  return (
    <>
      {refreshError && (
        <PageErrorAlert title="Settings refresh failed">
          {refreshError}
        </PageErrorAlert>
      )}
      {deleteError && !deleteTarget && (
        <PageErrorAlert title="Repository deletion failed">
          {deleteError}
        </PageErrorAlert>
      )}

      {repo.access.actor === 'Public' && (
        <PageErrorAlert title="Settings unavailable">
          Sign in as the owner or a repository member to view repository
          access.
        </PageErrorAlert>
      )}

      {repo.access.actor !== 'Public' && (
        <RepositoryMetadataForm
          key={repo.id}
          repo={repo}
          save={(metadata) => mutateAndRefresh(updateMetadata({ ...params, ...metadata }))}
        />
      )}

      {repo.access.actor !== 'Public' && <RepositoryViewsSection views={views} />}

      {dependencyCheck}

      {readsFullView && visibilityLog}

      {readsFullView && (
        <RepoCiSection
          checks={githubChecks}
          confirmPublic={() => confirmPublicGitHub(params)}
          disconnect={() => disconnectGitHub(params)}
          github={github}
          setMainPublication={(enabled) => setGitHubMainPublication({ ...params, enabled })}
          setRequiredChecks={(names) => setGitHubRequiredChecks({ ...params, names })}
          setReviewBots={(bots) => setGitHubReviewBots({ ...params, bots })}
          setReviewBotPullRequests={(enabled) => setGitHubReviewBotPullRequests({ ...params, enabled })}
          setReviewRequestComment={(comment) => setGitHubReviewRequestComment({ ...params, comment })}
          setRunImportCount={(count) => setGitHubRunImportCount({ ...params, count })}
          startAuthorization={() => startGitHubAuthorization(params)}
          startIssueImport={(view) => startGitHubIssueImport({ ...params, view })}
          startRunImport={() => startGitHubRunImport(params)}
          testConnection={() => testGitHubConnection(params)}
        />
      )}

      {repo.access.actor === 'Owner' && (
        <DangerZoneSection onDelete={() => dispatch({ repo, type: 'deleteTargetChanged' })} />
      )}

      {repo.access.actor === 'Member' && (
        <SectionRows>
          <SectionRow
            description="These permissions are assigned by the repository owner."
            icon={<ShieldCheck className="size-4" />}
            title="Your access"
          >
            <MemberAccessSummary permissions={repo.access} viewName={views.name(repo.access.view)} />
          </SectionRow>
        </SectionRows>
      )}

      {!collaboration && collaborationLoading && repo.access.actor === 'Owner' && (
        <AccessSection canInvite={repo.lifecycle_state === 'Ready'} ownerHandle={repo.owner_handle} />
      )}

      {collaboration && (
        <RepositoryMembersSection
          collaboration={collaboration}
          createInvite={createMemberInvite}
          createInviteLink={(inviteId) =>
            createInviteLink({ ...params, invite_id: inviteId })}
          deleteInvite={removeRepositoryInvite}
          sendInviteEmail={(inviteId) =>
            mutateAndRefresh(sendInviteEmail({ ...params, invite_id: inviteId }))}
          deleteMember={removeRepositoryMember}
          params={params}
          repo={repo}
          updateMember={updateRepositoryMember}
        />
      )}

      {deleteTarget && (
        <TypedConfirmationDialog
          confirmLabel="Delete"
          confirmation={deleteTarget.name}
          error={deleteError}
          onCancel={() =>
            dispatch({ repo: null, type: 'deleteTargetChanged' })
          }
          onConfirm={() => deleteRepository(deleteTarget)}
          purpose="permanently delete this repository"
          subject={deleteTarget.id}
          title="Delete repository"
          warning="This permanently removes the repo and stored Git data from Scope."
        />
      )}
    </>
  )
}

type RepoSettingsPageState = {
  deleteError: string | null
  deleteTarget: RepoSummaryResponse | null
}

type RepoSettingsPageAction =
  | { type: 'deleteFailed'; message: string }
  | { type: 'deleteStarted'; repo: RepoSummaryResponse }
  | { type: 'deleteTargetChanged'; repo: RepoSummaryResponse | null }

const initialRepoSettingsPageState: RepoSettingsPageState = {
  deleteError: null,
  deleteTarget: null,
}

function repoSettingsPageReducer(
  state: RepoSettingsPageState,
  action: RepoSettingsPageAction,
): RepoSettingsPageState {
  switch (action.type) {
    case 'deleteFailed':
      return { ...state, deleteError: action.message }
    case 'deleteStarted':
      return { ...state, deleteError: null, deleteTarget: action.repo }
    case 'deleteTargetChanged':
      return { ...state, deleteTarget: action.repo }
  }
}

async function mutateSettings<T>(
  mutation: Promise<T>,
  refresh: () => Promise<unknown>,
  onRefreshError: () => void,
): Promise<T> {
  const result = await mutation
  void Promise.resolve().then(refresh).catch(onRefreshError)
  return result
}
