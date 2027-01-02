import type { ProfileState } from '@/api/types'
import type { GitHubAuthorizeResponse, RepoSummaryResponse } from '@/api/types.generated'
import { ApplicationTopbar } from '@/components/application-topbar'
import { AppShell } from '@/components/app-shell'
import { PageContent, PageHeader } from '@/components/page-header'
import { Button } from '@/components/ui/button'
import { cn } from '@/lib/utils'
import { useHomeFlash } from '@/lib/home-flash'
import { Link } from '@tanstack/react-router'
import { CheckCircle2, Eye, Plus, Settings, X } from 'lucide-react'
import { useState } from 'react'
import { FirstRepositoryWalkthrough } from './first-repository-walkthrough'

export function OwnerProfilePage({ state, preview, startImport }: {
  state: ProfileState
  preview: boolean
  startImport: () => Promise<GitHubAuthorizeResponse>
}) {
  const flash = useHomeFlash()
  const { account, profile: { handle, repositories } } = state
  const ownProfile = account.user?.handle === handle
  const dashboard = ownProfile && !preview
  const hasRepositories = repositories.length > 0
  const [creating, setCreating] = useState(!hasRepositories)
  const showSetup = dashboard && creating
  const hasMemberAccess = repositories.some(repo => repo.access.actor === 'Member')
  const profileDescription = ownProfile ? 'Public profile preview'
    : hasMemberAccess ? 'Repositories you can access' : 'Public repositories'

  return (
    <AppShell header={<ApplicationTopbar />}>
      <PageContent className="[overflow-wrap:anywhere]">
        {(!showSetup || hasRepositories) && <div className="mb-6 flex flex-wrap items-center justify-between gap-4">
          <PageHeader
            title={dashboard ? 'Your repositories' : `@${handle}`}
            description={dashboard ? undefined : profileDescription}
          />
          {dashboard && (
            <div className="flex min-w-0 flex-wrap items-center gap-x-6 gap-y-3">
              <Link
                className="inline-flex items-center gap-2 text-sm text-muted-foreground hover:text-foreground hover:underline"
                params={{ owner: handle }}
                search={{ preview: 'public' }}
                to="/$owner"
              >
                <Eye aria-hidden className="size-4 shrink-0" /> Preview @{handle}’s public profile
              </Link>
              {(hasRepositories || !creating) && (
                <Button aria-controls={creating ? 'install' : undefined} aria-expanded={creating} onClick={() => setCreating(!creating)} type="button">
                  {creating ? <><X />Close setup</> : <><Plus />New repository</>}
                </Button>
              )}
            </div>
          )}
          {ownProfile && preview && (
            <Button asChild variant="secondary">
              <Link params={{ owner: handle }} to="/$owner">Back to your repositories</Link>
            </Button>
          )}
        </div>}
        {flash && (
          <p className="mb-5 flex items-center gap-2 text-sm text-success-strong" role="status">
            <CheckCircle2 aria-hidden className="size-4 shrink-0" />{flash}
          </p>
        )}
        {showSetup && (
          <FirstRepositoryWalkthrough
            cliInstallCommands={state.cliInstallCommands}
            finishLater={() => setCreating(false)}
            initialCliPlatform={state.initialCliPlatform}
            owner={handle}
            startImport={startImport}
          />
        )}
        {hasRepositories ? (
          <ul
            aria-label="Repositories"
            className={cn(
              'divide-y divide-border border-t border-border md:grid md:gap-x-8',
              repositories.some(repo => repo.access.actor === 'Owner')
                ? 'md:grid-cols-[minmax(0,1fr)_auto_auto]'
                : 'md:grid-cols-[minmax(0,1fr)_auto]',
            )}
          >
            {repositories.map(repo => <RepoListRow key={repo.id} repo={repo} showAccess={hasMemberAccess} />)}
          </ul>
        ) : !dashboard && (
          <p className="border-t border-border py-6 text-sm text-muted-foreground">
            {ownProfile ? 'No repositories have public files yet.' : 'No public repositories to show.'}
          </p>
        )}
      </PageContent>
    </AppShell>
  )
}

function RepoListRow({ repo, showAccess }: { repo: RepoSummaryResponse; showAccess: boolean }) {
  const params = { owner: repo.owner_handle, repo: repo.name }
  const waiting = repo.lifecycle_state === 'AwaitingFirstPush'
  const isPublic = repo.access.actor === 'Public'
  const owner = repo.access.actor === 'Owner'
  const view = repo.views.find(candidate => candidate.id === repo.access.view)
  const search = isPublic && view ? { view: view.id } : {}
  const access = showAccess ? repo.access.actor : null
  const viewLabel = view && !isPublic && !(owner && view.zones === 'all') ? `Opens in the ${view.name} view` : null
  const detail = waiting ? 'Waiting for the first push' : [access, viewLabel].filter(Boolean).join(' · ')
  return (
    <li className="relative col-span-full flex flex-wrap items-center gap-x-5 gap-y-2 py-5 md:grid md:grid-cols-subgrid md:gap-x-8">
      <div className="min-w-0 basis-full items-center gap-x-6 lg:grid lg:grid-cols-[minmax(0,1fr)_30%]">
        <div>
          <Link className="font-semibold tracking-tight after:absolute after:inset-0 hover:text-success-strong hover:underline" params={params} search={search} to="/$owner/$repo">
            {repo.name}
          </Link>
          {repo.description && <p className="mt-1 max-w-[62ch] text-sm leading-5 text-pretty text-muted-foreground">{repo.description}</p>}
        </div>
        {detail && <p className="mt-1 text-[13px] text-muted-foreground lg:mt-0">{detail}</p>}
      </div>
      <div className="relative text-sm empty:hidden md:col-start-2">
        {owner && repo.vcs_backend === 'native' && repo.access.can_change_file_visibility && !waiting && (
          <Link className="mr-4 inline-block py-1 font-medium hover:underline" params={params} search={{ setup: 'share' }} to="/$owner/$repo">Set up views</Link>
        )}
        {waiting ? (
          <Button asChild size="sm"><Link params={params} search={owner ? { setup: 'share' } : search} to="/$owner/$repo">Finish setup</Link></Button>
        ) : repo.open_request_count > 0 && (
          <Link className="inline-block py-1 text-success-strong hover:underline" params={params} search={search} to="/$owner/$repo/requests">
            {repo.open_request_count} open {repo.open_request_count === 1 ? 'request' : 'requests'}<span className="sr-only"> for {repo.name}</span>
          </Link>
        )}
      </div>
      {owner && (
        <Link className="relative inline-flex items-center gap-1.5 py-1 text-sm text-muted-foreground hover:text-foreground hover:underline md:col-start-3" params={params} to="/$owner/$repo/settings">
          <Settings aria-hidden className="size-3.5" /> Settings<span className="sr-only"> for {repo.name}</span>
        </Link>
      )}
    </li>
  )
}
