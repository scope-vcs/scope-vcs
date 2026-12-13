import type { RequestDiffStatResponse, RequestEventResponse } from '@/api/types.generated'
import { DiffStatSummary } from '@/components/diff-stat'
import { PanelState } from '@/components/empty-state'
import { PendingSurface } from '@/components/pending-surface'
import { RelativeTimestamp } from '@/components/timestamp'
import { Button } from '@/components/ui/button'
import { Popover } from '@/components/ui/popover'
import { TextSkeleton } from '@/components/ui/skeleton'
import {
  type DiffStat,
  diffStatFilesLabel,
  diffStatLabel,
  diffStatWithChanges,
} from '@/lib/diff-stat'
import { shortOid } from '@/lib/short-oid'
import { useHydrated } from '@/lib/use-hydrated'
import { useCachedResource } from '@/lib/use-cached-resource'
import { Link } from '@tanstack/react-router'
import { ChevronDown, GitCommit, Search } from 'lucide-react'
import { useMemo, useState, type ReactNode } from 'react'
import {
  requestActivityResource,
  type RequestActivitySource,
} from '../detail/request-activity-resource'
import { REQUEST_ACTIVITY_PAGE_SIZE } from '../discussion/request-discussion-api'
import { actorHandle } from '../detail/request-actor'

type ReviewRevision = { id: string; head: string; storageKey: string }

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
  const [reviewed, setReviewed] = useState(() => {
    try {
      return revision ? localStorage.getItem(revision.storageKey) : null
    } catch {
      return null
    }
  })
  const changed = useHydrated() && reviewed && revision && reviewed !== revision.id
  const changes = diffStatWithChanges(diffStat)
  return (
    <>
      <div className="inline-flex items-center">
        <Button asChild size="sm" variant="secondary">
          <Link aria-label={changes ? `Changes: ${diffStatLabel(changes)}` : undefined} params={params} search={(current) => ({ view: current.view })} to="/$owner/$repo/requests/$requestId/changes">
            {changes ? (
              <>
                <DiffStatSummary className="request-changes-stat-exact font-normal" detail="lines" stat={changes} />
                <DiffStatSummary className="request-changes-stat-compact font-normal" detail="compact" stat={changes} />
              </>
            ) : <><GitCommit /> Changes</>}
          </Link>
        </Button>
        {activity.identity && (
          <Popover
            align="auto"
            className="w-[min(30rem,calc(100vw-2rem))] p-0"
            label="Request changes"
            renderPanel={(close) => (
              <RequestChangesMenuPanel
                activity={activity}
                changes={changes}
                onNavigate={close}
                onReview={setReviewed}
                params={params}
                reviewed={reviewed}
                revision={revision}
              />
            )}
            renderTrigger={(props) => (
              <Button aria-label="Revisions" className="border-l border-border" size="icon-sm" title="Revisions" type="button" variant="ghost" {...props}>
                <ChevronDown />
              </Button>
            )}
          />
        )}
      </div>
      {changed && <span className="text-xs font-medium text-warning-strong" role="status">Updated since your review</span>}
    </>
  )
}

function RequestChangesMenuPanel({
  activity: { identity, load, version },
  changes,
  onNavigate,
  onReview,
  reviewed,
  revision,
  params,
}: {
  activity: RequestActivitySource
  changes: DiffStat | null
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
  const [saveError, setSaveError] = useState(false)
  const latestId = pushes[0]?.id
  const current = revision && latestId === revision.id && pushes[0]?.newHeadOid === revision.head && !resource.error && !resource.refreshing
  const lastReviewed = pushes.find((push) => push.id === reviewed)
  const partial = resource.status === 'loaded' &&
    (pushes.length === 0 || resource.value.events.length >= REQUEST_ACTIVITY_PAGE_SIZE)

  return (
    <MenuListPanel
      controls={(
        <search className="relative flex min-w-0 flex-1 items-center">
          <Search aria-hidden="true" className="pointer-events-none absolute left-2 size-3.5 text-muted-foreground" />
          <input
            aria-label="Search revisions"
            autoComplete="off"
            className="h-8 w-full min-w-0 rounded border border-border bg-background pr-2 pl-7 text-xs placeholder:text-muted-foreground focus-visible:outline-2 focus-visible:outline-ring"
            onChange={(event) => setQuery(event.target.value)}
            placeholder="Search by note, author, revision or commit"
            type="search"
            value={query}
          />
        </search>
      )}
    >
      <Link
        className="flex flex-wrap items-center gap-2 border-b border-border px-3 py-2.5 text-xs font-medium hover:bg-muted"
        onClick={onNavigate}
        params={params}
        search={(current) => ({ view: current.view })}
        to="/$owner/$repo/requests/$requestId/changes"
      >
        <GitCommit className="size-3.5" /> Current changes
        {changes && (
          <span className="ml-auto inline-flex items-center gap-2 font-normal text-muted-foreground">
            {diffStatFilesLabel(changes.changed_files)}
            <DiffStatSummary detail="lines" stat={changes} />
          </span>
        )}
      </Link>
      {revision && current && (
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border px-3 py-2">
          <span className="text-muted-foreground">
            {saveError ? 'Could not save your review on this device.'
              : reviewed === revision.id ? 'Reviewed on this device'
                : reviewed && !lastReviewed ? 'Your last review is outside this history.'
                  : 'Saved in this browser only.'}
          </span>
          {reviewed !== revision.id && (
            <Button onClick={() => {
              try {
                localStorage.setItem(revision.storageKey, revision.id)
                onReview(revision.id)
                setSaveError(false)
              } catch {
                setSaveError(true)
              }
            }} size="sm" type="button" variant="secondary">Mark reviewed · {shortOid(revision.head)}</Button>
          )}
        </div>
      )}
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
        <ul className="divide-y divide-border">
          {matches.map((push) => (
            <li key={push.id}>
              <Link
                className={MENU_LIST_ROW_CLASS}
                onClick={onNavigate}
                params={params}
                search={(current) => ({ view: current.view, revision: push.id, comparison: 'push' })}
                title={push.note ?? undefined}
                to="/$owner/$repo/requests/$requestId/changes"
              >
                <span className="min-w-0">
                  <span className="block truncate text-[13px] font-medium">{push.note ?? `Revision ${push.position}`}</span>
                  <span className="mt-0.5 flex min-w-0 items-center gap-1.5 truncate text-xs text-muted-foreground">
                    <span className="shrink-0 font-medium text-foreground/80">Revision {push.position}</span>
                    {push.id === latestId && (!revision || current) && <span className="shrink-0">· latest</span>}
                    {push.id === reviewed && <span>· Last reviewed</span>}
                    {current && lastReviewed && push.position > lastReviewed.position && <span className="text-success-strong">· Since your review</span>}
                    <span aria-hidden="true">·</span>
                    <span className="truncate">{actorHandle(push.actor)}</span>
                    <span aria-hidden="true">·</span>
                    <RelativeTimestamp value={push.createdAtUnix} />
                  </span>
                </span>
                <span className="hidden font-mono text-xs text-muted-foreground sm:inline">{shortOid(push.newHeadOid)}</span>
              </Link>
            </li>
          ))}
        </ul>
      )}
      {partial ? (
        <Link
          className="flex items-center justify-center gap-1 border-t border-border px-3 py-2.5 text-xs text-muted-foreground hover:bg-muted hover:text-foreground focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring"
          onClick={onNavigate}
          params={params}
          search={(current) => ({ view: current.view })}
          to="/$owner/$repo/requests/$requestId/changes"
        >
          {pushes.length === 0 ? 'Open changes' : 'View older revisions'}
        </Link>
      ) : null}
    </MenuListPanel>
  )
}

const MENU_LIST_ROW_CLASS =
  'grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 px-3 py-2.5 text-left hover:bg-muted focus-visible:bg-muted focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring'

function MenuListPanel({ children, controls }: { children: ReactNode; controls: ReactNode }) {
  return (
    <div className="text-xs">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border p-2">
        {controls}
      </div>
      <div className="max-h-[min(26rem,60vh)] overflow-y-auto">{children}</div>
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
