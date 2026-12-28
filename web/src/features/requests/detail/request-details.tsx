import type { RequestParams } from '@/api/types'
import type {
  RequestChangeResponse,
  RequestDetailResponse,
  RequestRatingResponse,
  RequestRatingsResponse,
  RequestSummaryResponse,
} from '@/api/types.generated'
import type { RateRequestInput } from '@/api/requests'
import { AbsoluteTimestamp } from '@/components/timestamp'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { RequestDisclosure } from './request-disclosure'
import { shortOid } from '@/lib/short-oid'
import { useCachedResource } from '@/lib/use-cached-resource'
import { ChevronDown, Copy } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import { copyText } from '@/lib/clipboard'
import { useViewingAs } from '../../repo-detail/use-viewing-as'
import { useRepoViews } from '../../repo-detail/repo-layout-context'
import { authorRecordSummary } from './request-author-record-model'
import { requestAuthorRoleLabel, requestViewLabel } from './request-labels'
import { useRequestWorkspace, useRequestWorkspaceQueue } from '../workspace/request-workspace-context'
import { DetailsRow, detailsRowClass } from './request-details-layout'
import { requestShowsInvitees } from './request-lifecycle-model'
import { RequestInvitees } from './request-invitees'
import { type RatingDraft, RequestRatingsSection, useRatingDraft } from './request-ratings-section'
import { requestRatingsResource } from './request-ratings-resource'
import type { RequestActionController } from './use-request-actions'

type RequestDetailsProps = {
  children: ReactNode
  actions: RequestActionController
  loadRatings: (signal: AbortSignal) => Promise<RequestRatingsResponse>
  onRate: (input: RateRequestInput) => Promise<RequestRatingResponse>
  params: RequestParams
  ratingsIdentity: string
  detail: RequestDetailResponse
}

export function RequestDetailsMenu(props: RequestDetailsProps) {
  const ratingDraft = useRatingDraft()
  return (
    <RequestDisclosure
      label="Request details"
      renderPanel={() => <RequestDetails {...props} ratingDraft={ratingDraft} />}
      renderTrigger={(trigger) => (
        <Button className="request-details-trigger" size="sm" type="button" variant="ghost" {...trigger}>
          Details
          <ChevronDown />
        </Button>
      )}
    />
  )
}

function RequestDetails({ actions, children, loadRatings, onRate, params, ratingDraft, ratingsIdentity, detail }: RequestDetailsProps & { ratingDraft: RatingDraft }) {
  const { request } = detail
  const workspace = useRequestWorkspace()
  const selected = useRequestWorkspaceQueue()?.selected
  const comparing = request.state === 'Open' && detail.links.alternatives.some(peer => peer.state === 'Open')
  const attention = selected?.request.id === request.id && !comparing ? selected.attention : null
  const claimAction = attention?.can_claim ? 'claim' : attention?.can_release ? 'release' : null
  const views = useRepoViews()
  const { view, options, select } = useViewingAs()
  const ratings = useCachedResource({
    fallbackError: 'Participant ratings are unavailable.',
    identity: ratingsIdentity,
    load: loadRatings,
    resource: requestRatingsResource,
  })
  return (
    <div className="text-[13px]">
      <details className="group/section" open>
        <summary><ChevronDown aria-hidden className="size-4 shrink-0 -rotate-90 group-open/section:rotate-0" />Request</summary>
        <div className="py-1 sm:pl-6">
          {request.permissions.can_edit_identity && <EditTitle actions={actions} key={request.title} request={request} />}
          {!request.ask || request.author_user_id ? (
            <DetailsRow label="Author">{requestAuthorRoleLabel(request)}</DetailsRow>
          ) : null}
          {detail.author_record && (
            <DetailsRow label="Track record">
              {authorRecordSummary(detail.author_record)}
            </DetailsRow>
          )}
          <DetailsRow action={<CopyButton label="handle" value={request.handle} />} label="Handle">{request.handle}</DetailsRow>
          <DetailsRow label="View">{view !== request.view && options.some(option => option.id === request.view)
            ? <button className="text-left underline" onClick={() => select(request.view)} type="button">Switch page to {views.name(request.view)} view</button>
            : requestViewLabel(request, views)}</DetailsRow>
          <DetailsRow label={request.submitted_at_unix ? 'Submitted' : 'Created'}>
            <AbsoluteTimestamp value={request.submitted_at_unix ?? request.created_at_unix} />
          </DetailsRow>
          {(detail.claimer ?? claimAction) && (
            <DetailsRow label="Reviewer" action={workspace && claimAction && (
              <Button disabled={workspace.pending} onClick={() => workspace.act({ action: claimAction })} size="sm" type="button" variant="ghost">
                {claimAction === 'claim' ? 'I’ll review this' : 'Release'}
              </Button>
            )}>
              {detail.claimer?.handle ?? 'Unclaimed'}
            </DetailsRow>
          )}
          {requestShowsInvitees(request, views) && <RequestInvitees actions={actions} request={request} />}
          {ratings.value ? (
            <RequestRatingsSection draft={ratingDraft} initial={ratings.value} onRate={onRate} params={params} />
          ) : (
            <DetailsRow
              action={ratings.error ? <Button className="h-6 px-1.5 text-xs" onClick={ratings.retry} size="sm" type="button" variant="ghost">Try again</Button> : null}
              label="Ratings"
            >
              <span className="text-muted-foreground" role={ratings.error ? 'alert' : 'status'}>
                {ratings.error ?? 'Loading…'}
              </span>
            </DetailsRow>
          )}
        </div>
      </details>
      {request.change && request.permissions.can_read_change && (
        <details className="group/section">
          <summary><ChevronDown aria-hidden className="size-4 shrink-0 -rotate-90 group-open/section:rotate-0" />Git and checkout</summary>
          <ChangeDetails change={request.change} detail={detail} />
        </details>
      )}
      <div className="mt-2 flex flex-wrap items-center gap-1 sm:pl-3.5">
        {workspace && attention?.can_restore && <Button disabled={workspace.pending} onClick={() => workspace.act({ action: 'restore' })} size="sm" type="button" variant="ghost">Restore</Button>}
        {workspace && attention?.can_set_aside && <Button disabled={workspace.pending} onClick={() => workspace.act({ action: 'settle' })} size="sm" type="button" variant="ghost">Set aside</Button>}
        {children}
      </div>
    </div>
  )
}

function ChangeDetails({ change, detail }: { change: RequestChangeResponse; detail: RequestDetailResponse }) {
  const { request, stack_navigation: { parent } } = detail
  const reviewBase = change.base.kind === 'main' ? change.base.review_base_oid : change.base.head_oid
  return (
    <div className="py-1 sm:pl-6">
      <DetailsRow action={<CopyButton label="branch" value={change.branch_name} />} label="Branch">
        <code title={change.branch_name}>{change.branch_name}</code>
      </DetailsRow>
      <DetailsRow action={<CopyButton label="head commit" value={change.head_oid} />} label="Head">
        <code className="font-mono">{shortOid(change.head_oid)}</code>
      </DetailsRow>
      <DetailsRow action={<CopyButton label="review base commit" value={reviewBase} />} label="Review base">
        <code className="font-mono">{shortOid(reviewBase)}</code>
      </DetailsRow>
      {parent?.kind === 'available' && change.base.kind === 'request' && (
        <DetailsRow action={<CopyButton label="current base commit" value={parent.request.head_oid} />} label="Base now">
          <code title={parent.request.handle}>{shortOid(parent.request.head_oid)}</code>
        </DetailsRow>
      )}
      <DetailsRow action={<CopyButton label="main ancestor" value={change.main_ancestor_oid} />} label="Main ancestor">
        <code className="font-mono">{shortOid(change.main_ancestor_oid)}</code>
        {change.main_ancestor_oid === reviewBase ? <span className="ml-1.5 text-muted-foreground">same as base</span> : null}
      </DetailsRow>
      {request.permissions.can_pull_branch && change.pushed_at_unix !== null && (
        <button
          aria-label="Copy checkout command"
          className={`${detailsRowClass} w-full rounded-sm text-left hover:bg-muted`}
          onClick={() => void copyText(`scope request checkout --request ${request.id}`)}
          type="button"
        >
          <span className="text-muted-foreground">Checkout</span>
          <span className="font-medium">Copy command</span>
          <Copy aria-hidden="true" className="mx-1.5 size-3" />
        </button>
      )}
    </div>
  )
}

function CopyButton({ label, value }: { label: string; value: string }) {
  return (
    <Button aria-label={`Copy ${label}`} onClick={() => void copyText(value)} size="icon-xs" title={`Copy ${label}`} type="button" variant="ghost">
      <Copy />
    </Button>
  )
}

function EditTitle({ actions, request }: { actions: RequestActionController; request: RequestSummaryResponse }) {
  const [title, setTitle] = useState(request.title)
  return (
    <form className="mb-2 flex items-center gap-2" onSubmit={(event) => {
      event.preventDefault()
      if (title.trim() !== request.title && !actions.pending) void actions.run({ action: 'rename', title })
    }}>
      <Input aria-label="Request title" className="h-8" onChange={(event) => setTitle(event.target.value)} required value={title} />
      <Button disabled={!title.trim() || title.trim() === request.title || actions.pending !== null} size="sm" type="submit" variant="secondary">Rename</Button>
    </form>
  )
}
