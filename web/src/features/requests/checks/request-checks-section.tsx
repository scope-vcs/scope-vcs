import type { RepoParams } from '@/api/types'
import type { RequestChecksResponse } from '@/api/types.generated'
import { cn } from '@/lib/utils'
import type { ReactNode } from 'react'
import { requestChecksSummary, requestPullRequestView, requestReviewBotRows } from './request-check-rows'
import { RequestCheckTrack } from './request-check-track'
import { RequestReviewBots } from './request-review-bots'
import {
  requestCheckEvaluationNote,
  requestChecksWorkflowWarning,
} from '../detail/request-labels'
import { CHECKS_SECTION_CLASS } from './request-checks-pending'
import './request-checks.css'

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
        {summary ? <RequestCheckTrack params={params} summary={summary} /> : null}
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
