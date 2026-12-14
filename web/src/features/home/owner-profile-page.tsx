import type { ProfileState } from '@/api/types'
import type { RepoSummaryResponse } from '@/api/types.generated'
import { ApplicationTopbar } from '@/components/application-topbar'
import { AppShell } from '@/components/app-shell'
import { PageContent, PageHeader } from '@/components/page-header'
import { Button } from '@/components/ui/button'
import { useHomeFlash } from '@/lib/home-flash'
import { Link } from '@tanstack/react-router'
import { CheckCircle2, Plus, X } from 'lucide-react'
import { useState } from 'react'
import { FirstRepositoryWalkthrough } from './first-repository-walkthrough'

export function OwnerProfilePage({ state, preview }: { state: ProfileState; preview: boolean }) {
  const flash = useHomeFlash()
  const { account, profile: { handle, repositories } } = state
  const ownProfile = account.user?.handle === handle
  const dashboard = ownProfile && !preview
  const [creating, setCreating] = useState(false)
  const hasRepositories = repositories.length > 0
  const showSetup = dashboard && (!hasRepositories || creating)
  const hasMemberAccess = repositories.some(repo => repo.access.actor === 'Member')
  const profileDescription = ownProfile ? 'Public profile preview'
    : hasMemberAccess ? 'Repositories you can access' : 'Public repositories'

  return (
    <AppShell header={<ApplicationTopbar />}>
      <PageContent>
        <div className="space-y-7 [overflow-wrap:anywhere]">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <PageHeader
              title={dashboard ? 'Your repositories' : `@${handle}`}
              description={dashboard ? (
                <Link className="text-sm text-success-strong hover:underline" params={{ owner: handle }} search={{ preview: 'public' }} to="/$owner">
                  Preview @{handle}’s public profile
                </Link>
              ) : profileDescription}
            />
            {dashboard && hasRepositories && (
              <Button aria-controls={creating ? 'install' : undefined} aria-expanded={creating} onClick={() => setCreating(!creating)} type="button">
                {creating ? <><X />Close setup</> : <><Plus />New repository</>}
              </Button>
            )}
            {ownProfile && preview && (
              <Button asChild variant="secondary">
                <Link params={{ owner: handle }} to="/$owner">Back to your repositories</Link>
              </Button>
            )}
          </div>
          {flash && (
            <p className="flex items-center gap-2 text-sm text-success-strong" role="status">
              <CheckCircle2 aria-hidden className="size-4 shrink-0" />{flash}
            </p>
          )}
          {showSetup && (
            <FirstRepositoryWalkthrough
              cliInstallCommands={state.cliInstallCommands}
              hasRepositories={hasRepositories}
              initialCliPlatform={state.initialCliPlatform}
              owner={handle}
            />
          )}
          {hasRepositories ? (
            <ul aria-label="Repositories" className="divide-y divide-border border-y border-border">
              {repositories.map(repo => <RepoListRow key={repo.id} repo={repo} showAccess={hasMemberAccess} />)}
            </ul>
          ) : !dashboard && (
            <p className="text-sm text-muted-foreground">
              {ownProfile ? 'No repositories have public files yet.' : 'No public repositories to show.'}
            </p>
          )}
        </div>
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
  const viewLabel = view && !isPublic ? `Opens in the ${view.name} view` : null
  const detail = waiting ? 'Waiting for the first push' : [access, viewLabel].filter(Boolean).join(' · ')
  return (
    <li className="relative flex flex-wrap items-center justify-between gap-x-4 gap-y-2 py-4">
      <div className="min-w-0 flex-[1_1_14rem]">
        <Link className="font-semibold after:absolute after:inset-0 hover:underline" params={params} search={search} to="/$owner/$repo">
          {repo.name}
        </Link>
        {repo.description && <p className="mt-1 text-sm leading-5">{repo.description}</p>}
        {detail && <p className="mt-1 text-[13px] text-muted-foreground">{detail}</p>}
      </div>
      <div className="relative flex max-w-full flex-wrap items-center gap-x-4 gap-y-2 empty:hidden">
        {!waiting && repo.open_request_count > 0 && (
          <Link className="py-1 text-sm text-success-strong hover:underline" params={params} search={search} to="/$owner/$repo/requests">
            {repo.open_request_count} open {repo.open_request_count === 1 ? 'request' : 'requests'}<span className="sr-only"> for {repo.name}</span>
          </Link>
        )}
        {owner && (
          <Link className="py-1 text-sm text-muted-foreground hover:text-foreground hover:underline" params={params} to="/$owner/$repo/settings">
            Settings<span className="sr-only"> for {repo.name}</span>
          </Link>
        )}
        {waiting && (
          <Button asChild size="sm"><Link params={params} search={search} to="/$owner/$repo">Finish setup</Link></Button>
        )}
      </div>
    </li>
  )
}
