import type { RepoParams, UpdateRepoMetadataInput } from '@/api/types'
import type {
  DeleteRepoResponse,
  GitHubChecksResponse,
  GitHubConnectionResponse,
  RepositoryCollaborationResponse,
  RepoSummaryResponse,
} from '@/api/types.generated'
import { PageErrorAlert } from '@/components/page-error-alert'
import { Button } from '@/components/ui/button'
import { TypedConfirmationDialog } from '@/components/typed-confirmation-dialog'
import { storeHomeFlash } from '@/lib/home-flash'
import { resourceErrorMessage, type CachedResource } from '@/lib/use-cached-resource'
import { useAuth } from '@clerk/tanstack-react-start'
import { Link, useLocation, useNavigate, useRouter } from '@tanstack/react-router'
import { useReducer, useState, type ReactNode } from 'react'
import { RepositoryMembersSection, type RepoCollaborationActions } from './repo-members-section'
import { MemberAccessSummary } from './repo-member-permissions'
import { RepoCiSection, type RepoCiActions } from './repo-ci-section'
import { RepositoryMetadataForm } from './repository-metadata-form'
import { AccessSection, DangerZoneSection, SettingsSection } from './repo-settings-sections'
import { useRepoLayout, useRepoSummaryRetention, useRepoViews } from './repo-layout-context'
import { RepositoryViewsSection } from './repo-views-section'

export function RepoSettingsPage({
  ciActions,
  closeInvite,
  inviting,
  collaboration,
  collaborationActions,
  collaborationLoading,
  dependencyCheck,
  deleteRepo,
  github,
  githubChecks,
  params,
  updateMetadata,
  visibilityLog,
}: {
  ciActions: RepoCiActions
  closeInvite: () => void
  inviting: boolean
  collaboration: RepositoryCollaborationResponse | null
  collaborationActions: RepoCollaborationActions
  collaborationLoading: boolean
  dependencyCheck?: ReactNode
  deleteRepo: (params: RepoParams) => Promise<DeleteRepoResponse>
  github: GitHubConnectionResponse | null
  githubChecks: CachedResource<GitHubChecksResponse>
  params: RepoParams
  updateMetadata: (input: Omit<UpdateRepoMetadataInput, keyof RepoParams>) => Promise<RepoSummaryResponse>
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

  const refreshing = <Args extends unknown[], T>(action: (...args: Args) => Promise<T>) =>
    (...args: Args) => mutateAndRefresh(action(...args))
  const memberActions: RepoCollaborationActions = {
    createInvite: refreshing(collaborationActions.createInvite),
    createInviteLink: collaborationActions.createInviteLink,
    deleteInvite: refreshing(collaborationActions.deleteInvite),
    deleteMember: refreshing(collaborationActions.deleteMember),
    sendInviteEmail: refreshing(collaborationActions.sendInviteEmail),
    updateMember: refreshing(collaborationActions.updateMember),
  }

  if (repo.access.actor === 'Public') return <SettingsAccessNotice params={params} />

  const owner = repo.access.actor === 'Owner'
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

      <RepositoryViewsSection members={owner ? collaboration?.members : undefined} params={params} />

      {owner && !collaboration && collaborationLoading && <AccessSection ownerHandle={repo.owner_handle} />}
      {owner && collaboration && (
        <RepositoryMembersSection
          actions={memberActions}
          closeInvite={closeInvite}
          collaboration={collaboration}
          inviting={inviting}
          repo={repo}
        />
      )}
      {!owner && (
        <SettingsSection title="Your access">
          <MemberAccessSummary permissions={repo.access} views={views} />
        </SettingsSection>
      )}

      {readsFullView && visibilityLog}
      {dependencyCheck}
      {readsFullView && (
        <RepoCiSection {...ciActions} checks={githubChecks} github={github} />
      )}

      <RepositoryMetadataForm
        key={repo.id}
        repo={repo}
        save={(metadata) => mutateAndRefresh(updateMetadata(metadata))}
      />

      {owner && (
        <DangerZoneSection onDelete={() => dispatch({ repo, type: 'deleteTargetChanged' })} />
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

function SettingsAccessNotice({ params }: { params: RepoParams }) {
  const { isSignedIn } = useAuth()
  const href = useLocation({ select: (location) => location.href })
  return (
    <section className="space-y-4">
      <h1 className="text-2xl font-semibold tracking-tight">
        {isSignedIn ? 'Repository settings are restricted' : 'Sign in to view settings'}
      </h1>
      <p className="text-sm text-muted-foreground">Only the owner and members can open settings for {params.owner}/{params.repo}.</p>
      <Button asChild>
        {isSignedIn
          ? <Link params={params} to="/$owner/$repo">Back to repository</Link>
          : <Link params={{ _splat: '' }} search={{ redirect_url: href }} to="/sign-in/$">Sign in and return</Link>}
      </Button>
    </section>
  )
}
