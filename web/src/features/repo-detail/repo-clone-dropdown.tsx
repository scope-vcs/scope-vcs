import { CopyableCodeBlock } from '@/components/copyable-code-block'
import { Button } from '@/components/ui/button'
import { Popover } from '@/components/ui/popover'
import { cn } from '@/lib/utils'
import { ChevronDown, Code2 } from 'lucide-react'
import type { ComponentProps } from 'react'
import { cloneCommands } from './clone-command'
import type { ReadableRepoSummary } from '@/api/types'
import type { ViewId } from '@/api/types.generated'

export function RepoCloneDropdown({
  cloneRemoteUrl,
  repo,
  view,
  viewName,
}: {
  cloneRemoteUrl: string
  repo: ReadableRepoSummary
  view: ViewId
  viewName: string
}) {
  const commands = cloneCommands({
    actor: repo.access.actor,
    owner: repo.owner_handle,
    readerView: repo.access.view,
    remoteUrl: cloneRemoteUrl,
    repo: repo.name,
    view,
  })

  return (
    <Popover
      className="mt-2 w-[min(420px,calc(100vw-2rem))] border-[var(--border-strong)]"
      label={`Clone the ${viewName} view`}
      renderPanel={() => (
        <div className="grid grid-cols-1 gap-3">
          <p className="truncate text-xs text-muted-foreground">Cloning the {viewName} view</p>
          {commands.map((command) => (
            <div className="min-w-0" key={command.label}>
              <div className="mb-2 flex h-6 items-center text-xs font-semibold leading-4">{command.label}</div>
              <CopyableCodeBlock copyLabel={command.copyLabel} value={command.value} />
            </div>
          ))}
        </div>
      )}
      renderTrigger={(props) => <CloneButton {...props} />}
    />
  )
}

export function CloneButton(props: ComponentProps<typeof Button>) {
  return (
    <Button size="sm" type="button" variant="secondary" {...props}>
      <Code2 className="size-3.5" />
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
