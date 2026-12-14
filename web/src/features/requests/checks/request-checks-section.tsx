import type { RepoParams } from '@/api/types'
import type { RequestChecksResponse } from '@/api/types.generated'
import { shortOid } from '@/lib/short-oid'
import { cn } from '@/lib/utils'
import type { ReactNode } from 'react'
import {
  requestChecksSummary,
  requestPullRequestView,
  requestReviewBotRows,
  type RequestChecksSummary,
  requestListedChecks,
  type RequestCheckRow,
  requestCheckGroups,
} from './request-check-rows'
import { RequestReviewBots } from './request-review-bots'
import { requestCheckEvaluationNote, requestChecksWorkflowWarning } from '../detail/request-labels'
import { CHECKS_SECTION_CLASS } from './request-checks-pending'
import './request-checks.css'
import { Popover } from '@/components/ui/popover'
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from '@/components/ui/tooltip'
import { ChevronDown, ChevronRight } from 'lucide-react'
import { Link } from '@tanstack/react-router'
import { RunStatusIcon } from '../../runs/run-status-icon'

export function RequestChecksSection({
  checks,
  error,
  extraItem,
  extraPanel,
  params,
}: {
  checks: RequestChecksResponse | null
  error: string | null
  extraItem?: ReactNode
  extraPanel?: ReactNode
  params: RepoParams
}) {
  const pullRequest = checks ? requestPullRequestView(checks.github_pull_request) : null
  const reviewBots = checks ? requestReviewBotRows(checks.review_bots) : []
  const activeChecks = checks !== null && (checks.state !== 'no-checks' || pullRequest !== null || reviewBots.length > 0) ? checks : null
  if (!activeChecks && !extraItem) return null

  const note = activeChecks ? requestCheckEvaluationNote(activeChecks) : null
  const warning = activeChecks ? requestChecksWorkflowWarning(activeChecks) : null
  const summary = activeChecks ? requestChecksSummary(activeChecks) : null
  const pullRequestNotice = activeChecks && pullRequest && (pullRequest.outOfStep || !reviewBots.length) ? pullRequest : null

  return (
    <section
      aria-label={activeChecks ? 'CI' : 'Dependency changes'}
      className={CHECKS_SECTION_CLASS}
    >
      <div className="request-checks-line pt-2.5 text-[13px] leading-5">
        {summary && activeChecks?.head_oid ? <RequestCheckTrack head={activeChecks.head_oid} params={params} summary={summary} /> : null}
        {activeChecks ? <RequestReviewBots bots={reviewBots} pullRequest={pullRequest} /> : null}
        {extraItem}
      </div>
      {activeChecks && error ? (
        <p className="mt-2 text-[13px] text-danger-strong" role="alert">
          {error}
        </p>
      ) : null}
      {note ? <p className="mt-2 text-[13px] text-muted-foreground">{note}</p> : null}
      {warning ? (
        <p className="mt-2 text-[13px] text-warning-strong" role="note">
          {warning}
        </p>
      ) : null}
      {summary?.startError ? (
        <p
          className={cn(
            'mt-1 break-words text-[13px]',
            summary.startError.failed ? 'text-danger-strong' : 'text-muted-foreground',
          )}
        >
          {summary.startError.text}
        </p>
      ) : null}
      {pullRequestNotice ? (
        <p className="mt-1 text-xs text-muted-foreground">
          {pullRequestNotice.url ? (
            <a className="hover:text-foreground hover:underline underline-offset-4" href={pullRequestNotice.url} rel="noreferrer" target="_blank">
              {pullRequestNotice.text}
            </a>
          ) : pullRequestNotice.text}
        </p>
      ) : null}
      {pullRequestNotice?.note ? (
        <p className={cn('mt-1 break-words text-xs', pullRequestNotice.note.failed ? 'text-danger-strong' : 'text-muted-foreground')}>
          {pullRequestNotice.note.text}
        </p>
      ) : null}
      {extraPanel}
    </section>
  )
}

function RequestCheckTrack({ head, params, summary }: { head: string; params: RepoParams; summary: RequestChecksSummary }) {
  const { status } = summary
  const label = status?.text
  const labelClass = cn('shrink-0 font-medium', status?.tone === 'danger' && 'text-danger-strong')
  if (!summary.track.length) return label ? <span className={labelClass}>{label}</span> : null
  return (
    <Popover
      align="auto"
      className="max-h-[min(26rem,60vh)] w-[min(22rem,calc(100vw-2rem))] overflow-y-auto"
      label="CI jobs"
      renderPanel={() => (
        <>
          <div className="mb-2 flex flex-wrap items-center justify-between gap-2 border-b border-border pb-2 text-xs text-muted-foreground">
            Repository CI
            <code title={head}>Head {shortOid(head)}</code>
          </div>
          <RequestCheckWorkflows params={params} rows={requestListedChecks(summary)} />
        </>
      )}
      renderTrigger={(props) => (
        <button
          {...props}
          aria-label={label ? ['CI', label, summary.counts].filter(Boolean).join(' · ') : 'CI jobs'}
          className="request-check-toggle"
          type="button"
        >
          <TooltipProvider delayDuration={0}>
            <span className="request-check-track" data-few={summary.track.length <= 2 || undefined}>
              {summary.track.map((check) => (
                <Tooltip key={check.key}>
                  <TooltipTrigger asChild>
                    <span className="request-check-bar" data-tone={check.tone} />
                  </TooltipTrigger>
                  <TooltipContent className="request-check-tooltip">
                    <span className="font-medium">{check.name}</span> {check.reason ?? check.state}
                  </TooltipContent>
                </Tooltip>
              ))}
            </span>
          </TooltipProvider>
          <span className={labelClass}>{label ?? 'CI jobs'}</span>
          <ChevronDown aria-hidden="true" />
        </button>
      )}
    />
  )
}

const ROW_CLASS = 'group flex min-w-0 items-center gap-2 rounded-md py-1.5 text-[13px]'

function RequestCheckWorkflows({ params, rows }: {
  params: RepoParams
  rows: RequestCheckRow[]
}) {
  const groups = requestCheckGroups(rows)
  const named = groups.length > 1
  return (
    <div className="grid min-w-0 gap-2">
      {groups.map((group) => (
        <section aria-label={group.kind === 'workflow' ? `${group.name} workflow` : 'Other results'} key={group.key}>
          {named ? (
            <h3 className="min-w-0 break-words text-xs text-muted-foreground">
              {group.kind === 'workflow' ? (
                <Link className="hover:text-foreground hover:underline" params={{ ...params, runId: group.runId }} to="/$owner/$repo/runs/$runId">
                  {group.name}
                </Link>
              ) : 'Other results'}
            </h3>
          ) : null}
          <ul aria-label={group.kind === 'workflow' ? `${group.name} jobs` : 'Results without a workflow'}>
            {group.jobs.map((row) => <li key={row.key}><ResultRow params={params} row={row} /></li>)}
          </ul>
        </section>
      ))}
    </div>
  )
}

function ResultRow({ params, row }: { params: RepoParams; row: RequestCheckRow }) {
  const content = (
    <>
      <RunStatusIcon state={row.state} />
      <span className="min-w-0 flex-1" title={row.name}>
        <span className={cn('block break-words', row.tone === 'inert' && 'text-muted-foreground')}>{row.leaf}</span>
        {row.parents.length ? <span className="block break-words text-xs text-muted-foreground">{row.parents.join(' / ')}</span> : null}
      </span>
      <span className={cn('shrink-0 text-xs text-muted-foreground', row.tone === 'danger' && 'text-danger-strong')}>
        {row.reason ?? row.state}
      </span>
      <ChevronRight aria-hidden="true" className={cn('size-3 shrink-0', row.run ? 'opacity-0 group-hover:opacity-100 group-focus-visible:opacity-100' : 'invisible')} />
    </>
  )
  return row.run ? (
    <Link className={cn(ROW_CLASS, '-mx-1.5 px-1.5 hover:bg-accent focus-visible:bg-accent')} hash={row.run.hash} params={{ ...params, runId: row.run.id }} to="/$owner/$repo/runs/$runId">
      {content}
    </Link>
  ) : <div className={ROW_CLASS}>{content}</div>
}
