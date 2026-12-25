import type { RequestDiffStatResponse, RequestEventResponse } from '@/api/types.generated'
import { PanelState } from '@/components/empty-state'
import { PendingSurface } from '@/components/pending-surface'
import { RelativeTimestamp } from '@/components/timestamp'
import { Button } from '@/components/ui/button'
import { RequestDisclosure } from '../detail/request-disclosure'
import { TextSkeleton } from '@/components/ui/skeleton'
import {
  diffStatLabel,
  diffStatWithChanges,
  abbreviatedCount,
} from '@/lib/diff-stat'
import { shortOid } from '@/lib/short-oid'
import { useHydrated } from '@/lib/use-hydrated'
import { useCachedResource } from '@/lib/use-cached-resource'
import { Link } from '@tanstack/react-router'
import { ChevronDown, GitCommit, Search } from 'lucide-react'
import { useMemo, useState } from 'react'
import {
  requestActivityResource,
  type RequestActivitySource,
} from '../detail/request-activity-resource'
import { REQUEST_ACTIVITY_PAGE_SIZE } from '../discussion/request-discussion-api'
import { actorHandle } from '../detail/request-actor'

import { readReview, ReviewCheckpoint, type ReviewRevision } from './request-review-checkpoint'

type RequestRouteParams = { owner: string; repo: string; requestId: string }

export function RequestChangesMenu({
  activity,
  diffStat,
  params,
  revision,
}: {
  activity: RequestActivitySource
  diffStat: RequestDiffStatResponse | null
  revision: ReviewRevision | null
  params: RequestRouteParams
}) {
  const [reviewed, setReviewed] = useState(() => readReview(revision))
  const changed = useHydrated() && reviewed && revision && reviewed !== revision.id
  const changes = diffStatWithChanges(diffStat)
  const link = (
    <Button asChild className={activity.identity ? 'rounded-r-none border-r-0' : undefined} size="sm" variant="secondary">
      <Link aria-label={changes ? `Changes: ${diffStatLabel(changes)}` : undefined} params={params} search={(current) => ({ view: current.view })} to="/$owner/$repo/requests/$requestId/changes">
        <GitCommit className="request-changes-icon" /> Changes
        {changes && (
          <span aria-hidden className="font-mono font-normal">
            {changes.additions > 0 && <span className="text-success">+{abbreviatedCount(changes.additions)}</span>}
            {changes.deletions > 0 && <span className="ml-1 text-danger">−{abbreviatedCount(changes.deletions)}</span>}
          </span>
        )}
      </Link>
    </Button>
  )
  return (
    <>
      {activity.identity ? (
        <RequestDisclosure
          label="Request changes"
          renderPanel={(close) => (
            <RequestChangesMenuPanel
              activity={activity}
              onNavigate={close}
              onReview={setReviewed}
              params={params}
              reviewed={reviewed}
              revision={revision}
            />
          )}
          renderTrigger={(props) => (
            <span className="inline-flex items-center">
              {link}
              <Button aria-label="Revisions" className="rounded-l-none pointer-coarse:w-11" size="icon-sm" title="Revisions" type="button" variant="secondary" {...props}>
                <ChevronDown />
              </Button>
            </span>
          )}
        />
      ) : link}
      {changed && <span className="text-xs font-medium text-warning-strong" role="status">Updated since your review</span>}
    </>
  )
}

function RequestChangesMenuPanel({
  activity: { identity, load, version },
  onNavigate,
  onReview,
  reviewed,
  revision,
  params,
}: {
  activity: RequestActivitySource
  onNavigate: () => void
  onReview: (revision: string) => void
  reviewed: string | null
  revision: ReviewRevision | null
  params: RequestRouteParams
}) {
  const [query, setQuery] = useState('')
  const resource = useCachedResource({
    fallbackError: 'Request pushes could not be loaded.',
    identity,
    load,
    resource: requestActivityResource,
    version,
  })
  const pushes = useMemo(() => requestRevisionPushes(resource.value?.events ?? []), [resource.value])
  const matches = useMemo(() => searchRequestRevisionPushes(pushes, query), [pushes, query])
  const latestId = pushes[0]?.id
  const current = revision !== null && latestId === revision.id && pushes[0]?.newHeadOid === revision.head && !resource.error && !resource.refreshing
  const lastReviewed = pushes.find((push) => push.id === reviewed)
  const partial = resource.status === 'loaded' &&
    (pushes.length === 0 || resource.value.events.length >= REQUEST_ACTIVITY_PAGE_SIZE)

  return (
    <div className="@container text-xs">
      <div className="mb-2 flex flex-wrap items-center gap-2">
        <search className="relative flex min-w-0 flex-[1_1_9rem] items-center">
          <Search aria-hidden="true" className="pointer-events-none absolute left-2 size-3.5 text-muted-foreground" />
          <input
            aria-label="Search revisions"
            autoComplete="off"
            className="h-8 w-full min-w-0 rounded border border-border bg-background pr-2 pl-7 text-xs placeholder:text-muted-foreground focus-visible:outline-2 focus-visible:outline-ring"
            onChange={(event) => setQuery(event.target.value)}
            placeholder="Filter revisions"
            type="search"
            value={query}
          />
        </search>
        {revision && <ReviewCheckpoint current={current} revision={revision} onReview={onReview} />}
      </div>
      {reviewed && !lastReviewed && current && <p className="mb-2 text-muted-foreground">Your last review is outside this history.</p>}
      <div className="max-h-[min(26rem,60dvh)] overflow-y-auto">
        {resource.status === 'failed' ? (
          <PanelState onRetry={resource.retry} tone="error">
            <span>{resource.error}</span>
          </PanelState>
        ) : resource.status !== 'loaded' ? (
          <PendingSurface label="Loading request pushes" onRetry={resource.retry}>
            <div className="grid gap-4 p-3">
              <TextSkeleton length="long" />
              <TextSkeleton length="medium" />
              <TextSkeleton length="long" />
            </div>
          </PendingSurface>
        ) : matches.length === 0 ? (
          <p className="px-3 py-6 text-center text-xs text-muted-foreground">
            {pushes.length === 0 ? 'No pushes in recent activity.' : 'No revisions match your search.'}
          </p>
        ) : (
          <ul>
            {matches.map((push) => (
              <li key={push.id}>
                <Link
                  className="grid grid-cols-[minmax(0,1fr)_auto] items-baseline gap-x-2 gap-y-1 rounded-md p-2 hover:bg-card focus-visible:-outline-offset-2 @[26rem]:grid-cols-[6rem_minmax(0,1fr)_auto]"
                  onClick={onNavigate}
                  params={params}
                  search={(current) => ({ view: current.view, revision: push.id, comparison: 'push' })}
                  title={push.note ?? undefined}
                  to="/$owner/$repo/requests/$requestId/changes"
                >
                  <span className="font-semibold tabular-nums">Revision {push.position}</span>
                  <span className="col-span-full flex min-w-0 flex-wrap gap-x-1.5 gap-y-1 text-muted-foreground @[26rem]:col-span-1">
                    {push.note && <span className="basis-full truncate text-[13px] font-medium text-foreground">{push.note}</span>}
                    <span className="wrap-anywhere">{actorHandle(push.actor)}</span>
                    <RelativeTimestamp value={push.createdAtUnix} />
                    {push.id === latestId && (!revision || current) && <span>· latest</span>}
                    {push.id === reviewed && <span>· Last reviewed</span>}
                    {current && lastReviewed && push.position > lastReviewed.position && <span className="text-success-strong">· Since your review</span>}
                  </span>
                  <code className="col-start-2 row-start-1 text-muted-foreground @[26rem]:col-start-3">{shortOid(push.newHeadOid)}</code>
                </Link>
              </li>
            ))}
          </ul>
        )}
        {partial ? (
          <Link
            className="flex items-center justify-center gap-1 px-3 py-2.5 text-xs text-muted-foreground hover:bg-muted hover:text-foreground focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring"
            onClick={onNavigate}
            params={params}
            search={(current) => ({ view: current.view })}
            to="/$owner/$repo/requests/$requestId/changes"
          >
            {pushes.length === 0 ? 'Open changes' : 'View older revisions'}
          </Link>
        ) : null}
      </div>
    </div>
  )
}

type RequestRevisionPush = {
  actor: RequestEventResponse['actor']
  createdAtUnix: number
  id: string
  newHeadOid: string
  note: string | null
  oldHeadOid: string
  position: number
}

function requestRevisionPushes(events: readonly RequestEventResponse[]): RequestRevisionPush[] {
  return events
    .flatMap((event) => {
      if (!('RevisionPushed' in event.payload)) return []
      const payload = event.payload.RevisionPushed
      return [{
        actor: event.actor,
        createdAtUnix: event.created_at_unix,
        id: event.id,
        newHeadOid: payload.new_head_oid,
        note: payload.note,
        oldHeadOid: payload.old_head_oid,
        position: event.position,
      }]
    })
    .sort((left, right) => right.position - left.position)
}

function searchRequestRevisionPushes(pushes: readonly RequestRevisionPush[], query: string) {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean)
  if (!words.length) return pushes
  return pushes.filter((push) => {
    const text = [
      `revision ${push.position}`,
      actorHandle(push.actor),
      push.note ?? '',
      push.oldHeadOid,
      push.newHeadOid,
    ].join(' ').toLowerCase()
    return words.every((word) => text.includes(word))
  })
}
