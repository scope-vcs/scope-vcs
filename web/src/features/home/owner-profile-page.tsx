import type { ProfileState } from '@/api/types'
import { ApplicationTopbar } from '@/components/application-topbar'
import { AppShell } from '@/components/app-shell'
import { PageContent, PageHeader } from '@/components/page-header'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { useHomeFlash } from '@/lib/home-flash'
import { CheckCircle2, GitBranch } from 'lucide-react'
import { FirstRepositoryWalkthrough } from './first-repository-walkthrough'
import type { RepoSummaryResponse, RepoLifecycleState } from '@/api/types.generated'
import { RepoPrimaryActionButton } from '@/components/repo-primary-action'
import { EmptyState } from '@/components/empty-state'
import { Link } from '@tanstack/react-router'
import { Badge } from '@/components/ui/badge'

export function OwnerProfilePage({ state }: { state: ProfileState }) {
  const flash = useHomeFlash()
  const { account, profile } = state
  const isOwner = account.user?.handle === profile.handle

  return (
    <AppShell
      header={<ApplicationTopbar />}
    >
      <PageContent>
        <PageHeader title={`@${profile.handle}`} />

        {flash && (
          <Alert className="mt-6">
            <CheckCircle2 className="size-4" />
            <AlertTitle>Success</AlertTitle>
            <AlertDescription>{flash}</AlertDescription>
          </Alert>
        )}

        {isOwner && profile.repositories.length === 0 ? (
          <FirstRepositoryWalkthrough
            cliInstallCommands={state.cliInstallCommands}
            initialCliPlatform={state.initialCliPlatform}
          />
        ) : (
          <RepoList isOwner={isOwner} repositories={profile.repositories} />
        )}
      </PageContent>
    </AppShell>
  )
}

function RepoList({
  isOwner,
  repositories,
}: {
  isOwner: boolean
  repositories: RepoSummaryResponse[]
}) {
  if (repositories.length === 0) {
    return (
      <EmptyState
        className="mt-6"
        description="This user does not have any repositories with public project files."
        icon={<GitBranch />}
        title="No repositories to show"
      />
    )
  }

  return (
    <ul className="mt-6 divide-y divide-border">
      {repositories.map((repo) => (
        <li key={repo.id}>
          <RepoListRow isOwner={isOwner} repo={repo} />
        </li>
      ))}
    </ul>
  )
}

function RepoListRow({ isOwner, repo }: { isOwner: boolean; repo: RepoSummaryResponse }) {
  const showLifecycle = repo.lifecycle_state !== 'Ready'

  return (
    <div className="group relative flex items-center gap-3 rounded-md py-3 transition-colors hover:bg-accent/50">
      <div className="min-w-0 flex-1">
        <Link
          className="text-sm leading-5 outline-none after:absolute after:inset-0"
          params={{ owner: repo.owner_handle, repo: repo.name }}
          to="/$owner/$repo"
        >
          <span className="text-muted-foreground">{repo.owner_handle}/</span>
          <span className="font-semibold text-foreground">{repo.name}</span>
        </Link>
        {(isOwner && showLifecycle) || repo.access.actor !== 'Public' ? (
          <div className="mt-1 flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
            {isOwner && showLifecycle && (
              <LifecycleBadge state={repo.lifecycle_state} />
            )}
            {repo.access.actor !== 'Public' && <span>{repo.access.actor}</span>}
          </div>
        ) : null}
      </div>

      <div className="relative z-10 flex shrink-0 items-center">
        <RepoPrimaryActionButton
          repo={repo}
          variant="secondary"
        />
      </div>
    </div>
  )
}

type BadgeVariant = 'success' | 'warning' | 'info'

const LIFECYCLE_VARIANT: Record<RepoLifecycleState, BadgeVariant> = {
  AwaitingFirstPush: 'info',
  Ready: 'success',
}

const LIFECYCLE_LABEL: Record<RepoLifecycleState, string> = {
  AwaitingFirstPush: 'Awaiting first push',
  Ready: 'Ready',
}

function LifecycleBadge({ state }: { state: RepoLifecycleState }) {
  return <Badge variant={LIFECYCLE_VARIANT[state]}>{LIFECYCLE_LABEL[state]}</Badge>
}
