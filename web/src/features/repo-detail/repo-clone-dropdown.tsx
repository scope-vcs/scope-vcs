import { apiPath } from '@/api/paths'
import { ApiRouteTemplates } from '@/api/types.generated'
import { CopyableCodeBlock } from '@/components/copyable-code-block'
import { Button } from '@/components/ui/button'
import { Popover } from '@/components/ui/popover'
import { useRepoLayout, useRepoViews } from './repo-layout-context'
import { useViewingAs } from './use-viewing-as'
import { pushImpact } from './repo-member-permission-model'
import { cn } from '@/lib/utils'
import { ChevronDown } from 'lucide-react'
import type { ComponentProps } from 'react'
import type { ReadableRepoSummary } from '@/api/types'
import type { ViewId, RepositoryActor } from '@/api/types.generated'

type CloneProps = {
  cloneRemoteUrl: string
  repo: ReadableRepoSummary
  view: ViewId
  viewName: string
}

export function RepoCloneDropdown(props: CloneProps) {
  return (
    <Popover
      align="auto"
      className="mt-2 w-[min(26rem,calc(100vw-2rem))] p-4"
      label={`Clone the ${props.viewName} view`}
      renderPanel={() => <RepoCloneCommands {...props} />}
      renderTrigger={(trigger) => <CloneButton {...trigger} />}
    />
  )
}

export function RepoCloneCommands({ cloneRemoteUrl, repo, view, viewName }: CloneProps) {
  const views = useRepoViews()
  const commands = cloneCommands({
    actor: repo.access.actor,
    owner: repo.owner_handle,
    readerView: repo.access.view,
    remoteUrl: cloneRemoteUrl,
    repo: repo.name,
    view,
  })

  return (
    <div className="grid grid-cols-1 gap-4">
      <p className="text-sm font-semibold wrap-anywhere">Clone {viewName} view</p>
      {repo.access.can_push && view === repo.access.view && view !== views.full && (
        <p className="text-xs text-warning-strong">{pushImpact(view, views)}</p>
      )}
      {commands.map((command) => (
        <div className="min-w-0" key={command.label}>
          <p className="mb-1.5 text-xs font-medium text-muted-foreground">{command.label}</p>
          <CopyableCodeBlock className="rounded-md border-0 bg-muted text-foreground shadow-none" copyLabel={command.copyLabel} value={command.value} />
        </div>
      ))}
    </div>
  )
}

export function repoCloneRemoteUrl(apiUrl: string, owner: string, repo: string, view: ViewId) {
  return apiUrl + apiPath(ApiRouteTemplates.gitRepo, { view, org: owner, repo })
}

export function RepoCloneCommand() {
  const { api_url, repo } = useRepoLayout()
  const { view } = useViewingAs()
  const [command] = cloneCommands({
    actor: repo.access.actor,
    owner: repo.owner_handle,
    readerView: repo.access.view,
    remoteUrl: repoCloneRemoteUrl(api_url, repo.owner_handle, repo.name, view),
    repo: repo.name,
    view,
  })
  return <CopyableCodeBlock className="w-full max-w-md" copyLabel={command.copyLabel} value={command.value} />
}

export function CloneButton(props: ComponentProps<typeof Button>) {
  return (
    <Button size="sm" type="button" variant="secondary" {...props}>
      <span>Clone</span>
      <ChevronDown
        className={cn(
          'size-3.5 text-muted-foreground transition-transform',
          props['aria-expanded'] && 'rotate-180',
        )}
      />
    </Button>
  )
}

type CloneCommand = {
  copyLabel: string
  label: string
  value: string
}

function cloneCommands({
  actor,
  owner,
  readerView,
  remoteUrl,
  repo,
  view,
}: {
  actor: RepositoryActor
  owner: string
  readerView: ViewId
  remoteUrl: string
  repo: string
  view: ViewId
}): [CloneCommand, ...CloneCommand[]] {
  if (actor === 'Public') {
    return [{ copyLabel: 'Copy Git clone command', label: 'Git over HTTPS', value: `git clone ${remoteUrl}` }]
  }
  const viewFlag = view === readerView ? '' : ` --view ${view}`
  return [
    { copyLabel: 'Copy Scope CLI clone command', label: 'Scope CLI', value: `scope clone ${owner}/${repo}${viewFlag}` },
    { copyLabel: 'Copy Git remote URL', label: 'Git remote', value: remoteUrl },
  ]
}
