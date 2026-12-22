import { VisibilityRequests } from './visibility-requests'
import { ThemeEditor } from '@/features/appearance/editor'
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
import { useEffect, useEffectEvent, useReducer, useState } from 'react'
import { RepositoryMembersSection, type RepoCollaborationActions } from './repo-members-section'
import { MemberAccessSummary } from './repo-member-permissions'
import { RepoCiSection, type RepoCiActions } from './repo-ci-section'
import { RepositoryMetadataForm } from './repository-metadata-form'
import { AccessSection, DangerZoneSection, SettingsSection } from './repo-settings-sections'
import { useRepoLayout, useRepoSummaryRetention, useRepoViews } from './repo-layout-context'
import { RepositoryVisibilitySection, useRepositoryDependencyClosure } from './repository-dependency-check'
import { useRepositorySearch } from '@/features/repo-search/repository-search-context'
import { cn } from '@/lib/utils'

const settingsSections = [
  ['views', 'File visibility'],
  ['visibility', 'Visibility requests'],
  ['people', 'People'],
  ['github', 'GitHub'],
  ['appearance', 'Appearance'],
  ['general', 'General'],
] as const

export type SettingsSectionId = typeof settingsSections[number][0] | 'invite' | 'history'

export function RepoSettingsPage({
  ciActions,
  closeInvite,
  section,
  collaboration,
  collaborationActions,
  collaborationLoading,
  deleteRepo,
  github,
  githubChecks,
  params,
  updateMetadata,
}: {
  ciActions: RepoCiActions
  closeInvite: () => void
  section: SettingsSectionId
  collaboration: RepositoryCollaborationResponse | null
  collaborationActions: RepoCollaborationActions
  collaborationLoading: boolean
  deleteRepo: (params: RepoParams) => Promise<DeleteRepoResponse>
  github: GitHubConnectionResponse | null
  githubChecks: CachedResource<GitHubChecksResponse>
  params: RepoParams
  updateMetadata: (input: Omit<UpdateRepoMetadataInput, keyof RepoParams>) => Promise<RepoSummaryResponse>
}) {
  const { isSignedIn } = useAuth()
  const navigate = useNavigate()
  const router = useRouter()
  const { repo } = useRepoLayout()
  const summary = useRepoSummaryRetention()
  const views = useRepoViews()
  const readsFullView = views.full !== null && views.mayRead(repo.access.view, views.full)
  const closure = useRepositoryDependencyClosure({ params, repo })
  const search = useRepositorySearch()
  const openHistory = useEffectEvent(() => search.open('visibility'))
  const historyRequested = section === 'history' && readsFullView && repo.access.actor !== 'Public'
  useEffect(() => {
    if (historyRequested) openHistory()
  }, [historyRequested])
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

  if (repo.access.actor === 'Public') return isSignedIn && section === 'appearance'
    ? <ThemeEditor repo={repo} /> : <SettingsAccessNotice params={params} />

  const owner = repo.access.actor === 'Owner'
  const showVisibility = readsFullView && repo.vcs_backend === 'native'
  const showGitHub = readsFullView && (github !== null || collaborationLoading)
  const enabled = (id: SettingsSectionId) => (id !== 'github' || showGitHub) && (id !== 'visibility' || showVisibility)
  const active = section === 'invite' ? 'people' : section === 'history' || !enabled(section) ? 'views' : section
  const broken = closure.presentation?.kind === 'ready' ? closure.presentation.summary.crossingCount : 0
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

      <div className="grid grid-cols-1 gap-y-6 lg:grid-cols-[10rem_minmax(0,1fr)] lg:gap-x-14">
        <header>
          <h1 className="page-title">Settings</h1>
          <nav
            aria-label="Settings sections"
            className="mt-3 flex flex-wrap gap-x-2 border-b border-border text-xs font-medium max-[370px]:grid max-[370px]:grid-cols-3 min-[410px]:gap-x-4 min-[450px]:text-[13px] sm:gap-x-7 sm:text-sm lg:mt-5 lg:flex-col lg:gap-1 lg:border-0"
          >
            {settingsSections.map(([id, label]) => !enabled(id) ? null : (
              <Link
                aria-current={active === id ? 'page' : undefined}
                className={cn(
                  'flex min-h-10 items-center gap-1.5 transition-colors hover:text-foreground max-lg:-mb-px max-lg:border-b-2 lg:-mx-2 lg:justify-between lg:rounded-sm lg:px-2',
                  active === id ? 'border-success font-semibold text-foreground lg:bg-muted'
                    : 'border-transparent text-muted-foreground lg:hover:bg-muted/60',
                )}
                key={id}
                params={params}
                search={{ section: id }}
                to="/$owner/$repo/settings"
              >
                {label}
                {id === 'views' && broken > 0 && (
                  <span className="font-medium text-danger-strong tabular-nums">
                    {broken.toLocaleString()}<span className="sr-only"> broken {broken === 1 ? 'import' : 'imports'}</span>
                  </span>
                )}
              </Link>
            ))}
          </nav>
        </header>

        <div className="min-w-0">
          <div hidden={active !== 'views'}>
            <RepositoryVisibilitySection
              closure={closure}
              key={repo.content_version}
              members={owner ? collaboration?.members : undefined}
              params={params}
              repo={repo}
            />
          </div>
          {active === 'visibility' && <VisibilityRequests params={params} />}
          {active === 'people' && (owner ? (
            collaboration ? (
              <RepositoryMembersSection
                actions={memberActions}
                closeInvite={closeInvite}
                collaboration={collaboration}
                inviting={section === 'invite'}
                repo={repo}
              />
            ) : <AccessSection ownerHandle={repo.owner_handle} />
          ) : (
            <SettingsSection title="Your access">
              <MemberAccessSummary permissions={repo.access} views={views} />
            </SettingsSection>
          ))}
          {active === 'github' && <RepoCiSection {...ciActions} checks={githubChecks} github={github} />}

          {active === 'appearance' && <ThemeEditor repo={repo} />}
          <div hidden={active !== 'general'} id="general">
            <RepositoryMetadataForm
              key={repo.id}
              repo={repo}
              save={(metadata) => mutateAndRefresh(updateMetadata(metadata))}
            />
            {owner && (
              <DangerZoneSection onDelete={() => dispatch({ repo, type: 'deleteTargetChanged' })} />
            )}
          </div>
        </div>
      </div>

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
      <h1 className="page-title">Settings</h1>
      <p className="text-sm text-muted-foreground">Settings are available to the owner and members of {params.owner}/{params.repo}.</p>
      <Button asChild size="sm" variant="secondary">
        {isSignedIn
          ? <Link params={params} to="/$owner/$repo">Back to repository</Link>
          : <Link params={{ _splat: '' }} search={{ redirect_url: href }} to="/sign-in/$">Sign in and return</Link>}
      </Button>
    </section>
  )
}
