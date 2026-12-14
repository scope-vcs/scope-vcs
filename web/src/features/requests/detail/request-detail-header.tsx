import type { RepoParams } from '@/api/types'
import type { RequestChecksResponse, RequestDetailResponse } from '@/api/types.generated'
import { RelativeTimestamp } from '@/components/timestamp'
import { Globe, LockKeyhole } from 'lucide-react'
import type { ReactNode } from 'react'
import { useRepoViews } from '../../repo-detail/repo-layout-context'
import { requestAskerName, requestAskOriginLabel } from './request-detail-model'
import { Link } from '@tanstack/react-router'
import { requestChecksSummary, requestFailedCheck } from '../checks/request-check-rows'
import { actorHandle } from './request-actor'
import { FACT_LINK_CLASS, LinkedRequestLink } from './request-fact-link'
import {
  REQUEST_LINK_WORDS,
  requestCloseReasonLabel,
  requestMergeabilityLabel,
  requestPublicChecksNote,
  requestStateMark,
} from './request-labels'
import { FeedbackLabel } from '../public-requests'
import { RequestStateMark } from './request-state-mark'

const DETAIL_CLASS = 'min-w-0 text-xs text-muted-foreground [overflow-wrap:anywhere]'

export function RequestDetailHeader({
  actions, backLink, checks, detail, params, ownerInvitation, stateActions,
}: {
  actions: ReactNode
  backLink: ReactNode
  checks: RequestChecksResponse | null
  detail: RequestDetailResponse
  params: RepoParams
  ownerInvitation: boolean
  stateActions: ReactNode
}) {
  const { asker, author, closer, links, request, stack_navigation: navigation } = detail
  const views = useRepoViews()
  const privateDraft = request.state === 'Draft' && request.author_role === 'Public' && !request.ask
  const publicNote = checks && request.permissions.can_read_change && !request.closed_at_unix ? requestPublicChecksNote(checks) : null
  const parent = navigation.parent?.kind === 'available' ? navigation.parent.request : null
  const waiting = request.change?.stack_status === 'waiting_for_parent' &&
    (request.mergeability.status === 'WaitingForParent' || request.mergeability.status === 'NotMaintainer')
  const Visibility = request.view === views.anyone && !privateDraft ? Globe : LockKeyhole

  return (
    <header className="request-detail-header px-(--app-inset) pt-3 min-[701px]:pt-5">
      <nav aria-label="Request navigation" className="mb-2 min-[701px]:hidden">{backLink}</nav>
      {ownerInvitation && <FeedbackLabel />}
      <h1 className="text-[24px] leading-[1.2] font-semibold tracking-[-0.035em] [overflow-wrap:anywhere] sm:text-[30px]">
        {request.title}
      </h1>
      <div className="request-detail-header-facts">
        <span className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-muted-foreground [overflow-wrap:anywhere]">
          <span className="font-medium text-foreground">{request.ask && asker ? requestAskerName(asker) : actorHandle(author)}</span>
          {request.ask ? 'asked' : null}
          <RelativeTimestamp value={request.ask?.asked_at_unix ?? request.submitted_at_unix ?? request.created_at_unix} />
          <span className="inline-flex items-center gap-1">
            <Visibility aria-hidden className="size-3.5 shrink-0" />
            {privateDraft ? 'Author and invitees only' : views.name(request.view)}
          </span>
        </span>
        {actions}
      </div>
      {request.ask?.origin.kind === 'github_issue' && (
        <a className={`${FACT_LINK_CLASS} text-xs`} href={request.ask.origin.source_url} rel="noreferrer" target="_blank">
          {requestAskOriginLabel(request.ask.origin)}
        </a>
      )}
      {links.resolves.map((resolved) => (
        <p className="mt-1 text-sm [overflow-wrap:anywhere]" key={resolved.id}>
          {REQUEST_LINK_WORDS.resolves} <LinkedRequestLink params={params} request={resolved} />
        </p>
      ))}
      {!ownerInvitation && (
        <div className="request-decision">
          {waiting ? (
            <span className="text-warning-strong [overflow-wrap:anywhere]">
              {parent ? <>Merge “<LinkedRequestLink params={params} request={parent} />” first</> : 'Waiting for an earlier request'}
            </span>
          ) : (
            <span className="inline-flex min-w-0 items-center gap-2 font-medium">
              <RequestStateMark mark={requestStateMark(request)} />
              {requestMergeabilityLabel(request)}
            </span>
          )}
          {request.closed_at_unix !== null ? (
            <span className={DETAIL_CLASS}>
              {closer && <>by {closer.handle} </>}
              <RelativeTimestamp value={request.closed_at_unix} />
              {links.close_named ? (
                <>, {request.close_reason === 'duplicate' ? REQUEST_LINK_WORDS.duplicateOf : REQUEST_LINK_WORDS.fixedBy}{' '}
                  <LinkedRequestLink params={params} request={links.close_named} /></>
              ) : request.close_reason ? `, ${requestCloseReasonLabel(request.close_reason)}` : null}
            </span>
          ) : request.merged_at_unix !== null
            ? <RelativeTimestamp className={DETAIL_CLASS} value={request.merged_at_unix} />
            : checks && request.mergeability.status === 'ChecksFailed'
              ? <FailedCheckLink checks={checks} params={params} />
              : null}
          {request.ask && author && <span>In progress by {author.handle}</span>}
          {stateActions}
          {publicNote && <p className="basis-full text-warning-strong">{publicNote}</p>}
        </div>
      )}
    </header>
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
