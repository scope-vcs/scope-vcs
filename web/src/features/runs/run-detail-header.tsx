import { SeparatedMeta } from '@/components/separated-meta'
import { cn } from '@/lib/utils'
import { Link } from '@tanstack/react-router'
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
  runId,
}: {
  action: ReactNode
  children: ReactNode
  error: string | null
  jobStates: readonly string[]
  name: string
  onFailure: (() => void) | undefined
  onRetry: () => void
  runId: string
}) {
  const tallies = runJobTallies(jobStates.map((jobState) => ({ state: jobState })))
  return (
    <header className="mb-4 border-b border-border pt-5 pb-4 lg:pt-7">
      <div className="flex items-center justify-between gap-3 text-[13px] text-muted-foreground">
        <div className="page-title min-w-0">
          <Link
            activeOptions={{ exact: true }}
            className="inline-flex items-center font-medium underline-offset-4 hover:text-foreground hover:underline pointer-coarse:min-h-11"
            from="/$owner/$repo/runs/$runId"
            hash={`run-${runId}`}
            hashScrollIntoView={false}
            search={({ view, workflow }) => ({ view, workflow })}
            to="/$owner/$repo/runs"
          >
            Runs
          </Link>
          <span aria-hidden className="mx-2 font-normal text-border-strong sm:mx-3">/</span>
          <h1 className="inline text-foreground">{name}</h1>
        </div>
        {action}
      </div>
      <div className="mt-2 flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1 text-[13px]">
        <SeparatedMeta className="text-muted-foreground">{children}</SeparatedMeta>
        {jobStates.length > 1 && tallies.length > 0 && (
          <ul aria-label="Jobs by status" className="flex flex-wrap items-center gap-x-3 tabular-nums">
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
