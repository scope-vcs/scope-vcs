import type { RunActionInput } from '@/api/types'
import { SeparatedMeta } from '@/components/separated-meta'
import { cn } from '@/lib/utils'
import { Link, useLocation } from '@tanstack/react-router'
import { ArrowLeft } from 'lucide-react'
import type { ReactNode } from 'react'
import { runJobTallies } from './run-job-tree-model'
import { RUN_TONE_TEXT_CLASS } from './run-status-icon'
import { runStatus } from './run-status'

export function RunPageHeader({
  action,
  children,
  error,
  jobStates,
  name,
  onFailure,
  onRetry,
  params,
}: {
  action: ReactNode
  children: ReactNode
  error: string | null
  jobStates: readonly string[]
  name: string
  onFailure: (() => void) | undefined
  onRetry: () => void
  params: RunActionInput
}) {
  const runsWorkflow = useLocation({ select: (location) => location.state.runsWorkflow })
  const tallies = runJobTallies(jobStates.map((jobState) => ({ state: jobState })))
  return (
    <header className="pb-5 pt-5 lg:pt-7">
      <div className="flex items-center justify-between gap-3 text-sm text-muted-foreground">
        <Link
          className="inline-flex items-center gap-1.5 hover:text-foreground"
          hash={runsWorkflow === undefined ? undefined : `run-${params.run_id}`}
          hashScrollIntoView={{ block: 'center' }}
          state={{ runsWorkflow }}
          params={{ owner: params.owner, repo: params.repo }}
          to="/$owner/$repo/runs"
        >
          <ArrowLeft aria-hidden="true" className="size-3.5" /> Runs
        </Link>
        {action}
      </div>
      <div className="mt-4 flex flex-wrap items-center justify-between gap-x-4 gap-y-1">
        <h1 className="page-title wrap-anywhere">{name}</h1>
        {jobStates.length > 1 && tallies.length > 0 && (
          <ul aria-label="Jobs by status" className="flex flex-wrap items-center gap-x-3 text-sm tabular-nums">
            {tallies.map((tally) => (
              <li className={RUN_TONE_TEXT_CLASS[tally.tone]} key={tally.tone}>
                {tally.tone === 'danger' && onFailure ? (
                  <button className="underline underline-offset-2" onClick={onFailure} title="View first failed job" type="button">
                    {tally.count} {tally.label}
                  </button>
                ) : `${tally.count} ${tally.label}`}
              </li>
            ))}
          </ul>
        )}
      </div>
      <SeparatedMeta className="mt-1.5 text-[13px] text-muted-foreground">{children}</SeparatedMeta>
      <LiveUpdatesPaused error={error} onRetry={onRetry} />
    </header>
  )
}

export function RunHeaderStatus({ children, state }: { children: ReactNode; state: string }) {
  return (
    <span className={cn('font-medium', RUN_TONE_TEXT_CLASS[runStatus(state).tone])} suppressHydrationWarning>
      {children}
    </span>
  )
}

function LiveUpdatesPaused({ error, onRetry }: { error: string | null; onRetry: () => void }) {
  if (!error) return null
  return (
    <p
      className="flex basis-full flex-wrap items-center gap-2 text-xs text-muted-foreground"
      role="status"
    >
      <span>Live updates paused. {error}</span>
      <button
        className="underline underline-offset-2 hover:text-foreground"
        onClick={onRetry}
        type="button"
      >
        Retry now
      </button>
    </p>
  )
}
