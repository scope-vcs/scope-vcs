import type { ProfileState } from '@/api/types'
import type { RepoSummaryResponse } from '@/api/types.generated'
import { ApplicationTopbar } from '@/components/application-topbar'
import { AppShell } from '@/components/app-shell'
import { PageContent, PageHeader } from '@/components/page-header'
import { Button } from '@/components/ui/button'
import { useHomeFlash } from '@/lib/home-flash'
import { Link } from '@tanstack/react-router'
import { ArrowRight, CheckCircle2, ChevronRight, Plus, X } from 'lucide-react'
import { useState } from 'react'
import { FirstRepositoryWalkthrough } from './first-repository-walkthrough'

export function OwnerProfilePage({ state, preview }: { state: ProfileState; preview: boolean }) {
  const flash = useHomeFlash()
  const { account, profile: { handle, repositories } } = state
  const ownProfile = account.user?.handle === handle
  const dashboard = ownProfile && !preview
  const [creating, setCreating] = useState(false)
  const showSetup = dashboard && (!repositories.length || creating)
  const hasMemberAccess = repositories.some(repo => repo.access.actor === 'Member')

  return (
    <AppShell header={<ApplicationTopbar />}>
      <PageContent>
        <div className="mx-auto max-w-[700px] space-y-7 [overflow-wrap:anywhere]">
          <div className="flex flex-wrap items-start justify-between gap-4">
            <PageHeader
              title={dashboard ? 'Your repositories' : `@${handle}`}
              description={dashboard
                ? `Signed in as @${handle}`
                : hasMemberAccess ? 'Repositories you can access' : 'Public repositories'}
            />
            {dashboard && repositories.length > 0 && (
              <Button aria-expanded={creating} onClick={() => setCreating(!creating)} type="button">
                {creating ? <><X />Close setup</> : <><Plus />New repository</>}
              </Button>
            )}
            {ownProfile && preview && (
              <Button asChild variant="secondary">
                <Link params={{ owner: handle }} to="/$owner">Your repositories</Link>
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
              initialCliPlatform={state.initialCliPlatform}
              owner={handle}
            />
          )}
          {repositories.length > 0 ? (
            <ul aria-label="Repositories" className="divide-y divide-border border-y border-border">
              {repositories.map(repo => <RepoListRow key={repo.id} repo={repo} />)}
            </ul>
          ) : !dashboard && (
            <p className="border-y border-border py-5 text-sm text-muted-foreground">
              @{handle} has no public repositories to show.
            </p>
          )}
          {dashboard && (
            <section>
              <h2 className="mb-3 text-lg font-semibold tracking-tight">Your public profile</h2>
              <Link
                className="flex items-center justify-between gap-3 border-y border-border py-4 hover:bg-muted"
                params={{ owner: handle }}
                search={{ preview: 'public' }}
                to="/$owner"
              >
                <span className="min-w-0 font-medium">
                  @{handle}
                  <span className="mt-1 block text-[13px] font-normal text-muted-foreground">See what signed-out visitors can discover.</span>
                </span>
                <ChevronRight aria-hidden className="size-4 shrink-0" />
              </Link>
            </section>
          )}
        </div>
      </PageContent>
    </AppShell>
  )
}

function RepoListRow({ repo }: { repo: RepoSummaryResponse }) {
  const params = { owner: repo.owner_handle, repo: repo.name }
  const waiting = repo.lifecycle_state === 'AwaitingFirstPush'
  const isPublic = repo.access.actor === 'Public'
  const view = repo.views.find(candidate => candidate.id === repo.access.view)
  const search = isPublic && view ? { view: view.id } : {}
  return (
    <li className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 py-4">
      <div className="min-w-0 flex-[1_1_14rem]">
        <Link className="font-semibold hover:underline" params={params} search={search} to="/$owner/$repo">
          {repo.name}
        </Link>
        {repo.description && <p className="mt-1 text-sm leading-5">{repo.description}</p>}
        <p className="mt-1 text-[13px] text-muted-foreground">
          {waiting && 'Waiting for its first push · '}
          {!isPublic && repo.access.actor}
          {view && <span>{!isPublic && ' · '}{view.name} view</span>}
        </p>
      </div>
      <div className="flex max-w-full flex-wrap items-center gap-x-4 gap-y-2">
        {!waiting && repo.open_request_count > 0 && (
          <Link className="text-[13px] text-success-strong hover:underline" params={params} search={search} to="/$owner/$repo/requests">
            {repo.open_request_count} open {repo.open_request_count === 1 ? 'request' : 'requests'}
          </Link>
        )}
        {repo.access.actor === 'Owner' && (
          <Link className="text-[13px] text-muted-foreground hover:underline" params={params} to="/$owner/$repo/settings">
            Settings
          </Link>
        )}
        <Button asChild size="sm" variant={waiting ? 'default' : 'secondary'}>
          <Link params={params} search={search} to="/$owner/$repo">
            {waiting ? 'Finish setup' : isPublic ? 'Explore' : 'Open'} <ArrowRight aria-hidden />
          </Link>
        </Button>
      </div>
    </li>
  )
}
