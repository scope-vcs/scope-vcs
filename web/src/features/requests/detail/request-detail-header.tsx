import type { RepoParams } from '@/api/types'
import type { RequestChecksResponse, RequestDetailResponse } from '@/api/types.generated'
import { RelativeTimestamp } from '@/components/timestamp'
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from '@/components/ui/tooltip'
import { useRepoViews } from '../../repo-detail/repo-layout-context'
import { RequestDependency } from './request-stack-context'
import { RequestStateMark } from './request-state-mark'
import { Link } from '@tanstack/react-router'
import { Globe } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import { requestChecksSummary, requestFailedCheck } from '../checks/request-check-rows'
import { requestAskerName, requestAskOriginLabel } from './request-detail-model'
import { FACT_LINK_CLASS, LinkedRequestLink } from './request-fact-link'
import {
  REQUEST_LINK_WORDS,
  requestCloseReasonLabel,
  requestMergeabilityLabel,
  requestPublicChecksNote,
  requestStateMark,
} from './request-labels'
import { FeedbackLabel } from '../public-requests'

const DETAIL_CLASS = 'text-[13px] leading-5 text-muted-foreground'

export function RequestDetailHeader({
  actions,
  decision,
  checks,
  detail,
  params,
  ownerInvitation,
}: {
  actions: ReactNode
  decision: ReactNode
  checks: RequestChecksResponse | null
  detail: RequestDetailResponse
  params: RepoParams
  ownerInvitation?: boolean
}) {
  const { asker, author, claimer, closer, links, request } = detail
  const views = useRepoViews()
  const actor = author?.handle ?? (asker && requestAskerName(asker))
  const parent = detail.stack_navigation.parent
  const status = request.mergeability.status
  const waitingForParent = parent && (status === 'WaitingForParent' ||
    (status === 'NotMaintainer' && parent.kind === 'available' && parent.request.state === 'Open'))
  const closed = request.closed_at_unix !== null
  const publicNote = checks && request.permissions.can_read_change && !closed ? requestPublicChecksNote(checks) : null

  return (
    <header className="request-detail-header">
      {ownerInvitation && <FeedbackLabel />}
      <h2 className="review-heading">{request.title}</h2>
      <div className="request-detail-header-facts">
        <div className="request-detail-header-meta">
          {actor && <span className="font-medium text-foreground">{actor}</span>}
          <span>{views.name(request.view)} view</span>
          {!closed && !request.merged_at_unix && <RelativeTimestamp value={request.updated_at_unix} />}
          {request.ask?.origin.kind === 'github_issue' && (
            <a className={FACT_LINK_CLASS} href={request.ask.origin.source_url} rel="noreferrer" target="_blank">
              {requestAskOriginLabel(request.ask.origin)}
            </a>
          )}
          {request.state === 'Draft' && request.author_role === 'Public' && !request.ask && (
            <span>Private draft · Author and invitees only</span>
          )}
          {claimer && (
            <span>Reviewer <span className="text-foreground">{claimer.handle}</span></span>
          )}
          {publicNote ? <PublicChecksLabel note={publicNote} /> : null}
        </div>
        <div className="request-detail-header-actions">{actions}</div>
      </div>
      <div className="review-decision">
        <div className="review-status">
          {!waitingForParent && (
            <span className="inline-flex items-center gap-2 font-medium" title={request.mergeability.reason ?? undefined}>
              <RequestStateMark className="size-4" mark={requestStateMark(request)} />
              {requestMergeabilityLabel(request)}
            </span>
          )}
          {request.closed_at_unix !== null ? (
            <span className={`${DETAIL_CLASS} min-w-0 [overflow-wrap:anywhere]`}>
              {closer ? <>by <span className="text-foreground">{closer.handle}</span>{' '}</> : null}
              <RelativeTimestamp value={request.closed_at_unix} />
              {links.close_named ? (
                <>
                  , {request.close_reason === 'duplicate' ? REQUEST_LINK_WORDS.duplicateOf : REQUEST_LINK_WORDS.fixedBy}{' '}
                  <LinkedRequestLink params={params} request={links.close_named} />
                </>
              ) : request.close_reason ? `, ${requestCloseReasonLabel(request.close_reason)}` : null}
            </span>
          ) : request.merged_at_unix !== null
            ? <RelativeTimestamp className={DETAIL_CLASS} value={request.merged_at_unix} />
            : checks && request.mergeability.status === 'ChecksFailed'
              ? <FailedCheckLink checks={checks} params={params} />
              : null}
          <RequestDependency detail={detail} params={params} />
        </div>
        <div className="review-actions">{decision}</div>
      </div>
    </header>
  )
}

function PublicChecksLabel({ note }: { note: string }) {
  const [open, setOpen] = useState(false)
  return (
    <TooltipProvider delayDuration={0}>
      <Tooltip onOpenChange={setOpen} open={open}>
        <TooltipTrigger asChild onClick={(event) => {
          event.preventDefault()
          setOpen(true)
        }}>
          <button
            className="inline-flex items-center gap-1 rounded-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
            type="button"
          >
            <Globe aria-hidden="true" className="size-3.5" />
            Public
          </button>
        </TooltipTrigger>
        <TooltipContent>{note}</TooltipContent>
      </Tooltip>
    </TooltipProvider>
  )
}

function FailedCheckLink({ checks, params }: { checks: RequestChecksResponse; params: RepoParams }) {
  const failed = requestFailedCheck(requestChecksSummary(checks))
  if (!failed) return null
  const { check, others } = failed
  return (
    <span className={`${DETAIL_CLASS} [overflow-wrap:anywhere]`}>
      {check.run ? (
        <Link
          className={FACT_LINK_CLASS}
          hash={check.run.hash}
          params={{ ...params, runId: check.run.id }}
          to="/$owner/$repo/runs/$runId"
        >
          {check.name}
        </Link>
      ) : check.name}
      {others ? ` and ${others} more` : null}
    </span>
  )
}
