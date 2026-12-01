import type { RequestEventResponse } from '@/api/types.generated'
import { PanelState } from '@/components/empty-state'
import { PendingSurface } from '@/components/pending-surface'
import { RelativeTimestamp } from '@/components/timestamp'
import { Button } from '@/components/ui/button'
import { Popover } from '@/components/ui/popover'
import { TextSkeleton } from '@/components/ui/text-skeleton'
import { formatUnixDayLabel, unixCalendarDay } from '@/lib/date-format'
import { useCachedResource } from '@/lib/use-cached-resource'
import { useHydrated } from '@/lib/use-hydrated'
import { cn } from '@/lib/utils'
import { Link } from '@tanstack/react-router'
import { ChevronDown, ChevronRight } from 'lucide-react'
import { useCallback, useRef } from 'react'
import { REQUEST_ACTIVITY_PAGE_SIZE } from '../discussion/request-discussion-api'
import { actorHandle } from './request-actor'
import { requestActivityResource, type RequestActivitySource } from './request-activity-resource'
import { eventKindLabel, requestEventDetail } from './request-labels'

type RequestRouteParams = { owner: string; repo: string; requestId: string }

export function RequestActivityTimeline({
  activity,
  params,
}: {
  activity: RequestActivitySource
  params: RequestRouteParams
}) {
  return (
    <Popover
      align="auto"
      className="w-[min(22rem,calc(100vw-2rem))] p-0"
      label="Request history"
      renderPanel={(close) => <RequestActivityTimelinePanel activity={activity} onNavigate={close} params={params} />}
      renderTrigger={(trigger) => (
        <button
          className="-my-1 inline-flex items-center gap-1 whitespace-nowrap rounded px-1.5 py-1 text-sm leading-6 text-muted-foreground hover:bg-muted hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring aria-expanded:bg-muted aria-expanded:text-foreground"
          type="button"
          {...trigger}
        >
          History
          <ChevronDown aria-hidden="true" className="size-3.5" />
        </button>
      )}
    />
  )
}

function RequestActivityTimelinePanel({
  activity: { identity, load, version },
  onNavigate,
  params,
}: {
  activity: RequestActivitySource
  onNavigate: () => void
  params: RequestRouteParams
}) {
  const hydrated = useHydrated()
  const list = useRef<HTMLOListElement | null>(null)
  const focusList = useCallback((element: HTMLOListElement | null) => {
    list.current = element
    element?.focus({ preventScroll: true })
  }, [])
  const resource = useCachedResource({
    fallbackError: 'Request history could not be loaded.',
    identity,
    load,
    resource: requestActivityResource,
    version,
  })
  if (resource.status === 'failed') {
    return (
      <PanelState className="min-h-40" tone="error">
        <span>{resource.error}</span>
        <Button onClick={resource.retry} size="sm" variant="secondary">Retry</Button>
      </PanelState>
    )
  }
  if (resource.status !== 'loaded') {
    return (
      <PendingSurface label="Loading request history" onRetry={resource.retry}>
        <div className="grid gap-4 p-4">
          <TextSkeleton length="long" />
          <TextSkeleton length="medium" />
          <TextSkeleton length="long" />
        </div>
      </PendingSurface>
    )
  }
  const events = [...resource.value.events].reverse()
  return (
    <div className="text-xs leading-[1.45]">
      {resource.error ? (
        <div className="flex items-center gap-3 border-b border-border px-3 py-2 text-danger-strong" role="alert">
          <span className="min-w-0 flex-1">{resource.error}</span>
          <Button
            onClick={() => {
              list.current?.focus({ preventScroll: true })
              resource.retry()
            }}
            size="sm"
            variant="secondary"
          >
            Retry
          </Button>
        </div>
      ) : null}
      {events.length === 0 ? (
        <p className="px-4 py-6 text-center text-muted-foreground">No activity yet.</p>
      ) : (
        <ol
          aria-label="Request events, newest first"
          className="max-h-[min(26rem,calc(100dvh-12rem))] overflow-y-auto px-3 py-2.5 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring"
          ref={focusList}
          tabIndex={0}
        >
          {events.map((event, index) => {
            const previous = events[index - 1]
            const startsDay = !previous ||
              unixCalendarDay(previous.created_at_unix, hydrated) !== unixCalendarDay(event.created_at_unix, hydrated)
            return (
              <li className="group pb-3 last:pb-0" key={event.id}>
                {startsDay ? (
                  <p className="pb-2 pl-5 text-[11px] text-muted-foreground">{formatUnixDayLabel(event.created_at_unix, hydrated)}</p>
                ) : null}
                <div className="relative pl-5">
                  <span aria-hidden="true" className="absolute top-3 -bottom-3 left-1 w-px bg-border-strong group-last:hidden" />
                  <span aria-hidden="true" className={cn('absolute top-1 left-0 size-[9px] rounded-full border-[1.5px]', eventDotClass(event.kind))} />
                  <TimelineEvent event={event} onNavigate={onNavigate} params={params} />
                </div>
              </li>
            )
          })}
        </ol>
      )}
      {resource.value.events.length === REQUEST_ACTIVITY_PAGE_SIZE ? (
        <p className="border-t border-border px-3 py-2 text-muted-foreground">
          Showing the latest {REQUEST_ACTIVITY_PAGE_SIZE} events.
        </p>
      ) : null}
    </div>
  )
}

function TimelineEvent({
  event,
  onNavigate,
  params,
}: {
  event: RequestEventResponse
  onNavigate: () => void
  params: RequestRouteParams
}) {
  const { code, text } = requestEventDetail(event)
  const pushed = event.kind === 'RevisionPushed'
  const content = (
    <>
      <span className="flex items-baseline gap-2.5">
        <span className="min-w-0 flex-1 truncate">
          <span className="font-medium">{eventKindLabel(event.kind)}</span>{' '}
          <span className="text-muted-foreground">{actorHandle(event.actor)}</span>
        </span>
        <RelativeTimestamp className="shrink-0 text-muted-foreground tabular-nums" value={event.created_at_unix} />
        <ChevronRight aria-hidden="true" className={cn('-mr-1 size-3.5 shrink-0 self-center', pushed ? null : 'invisible')} />
      </span>
      {code ? <span className="block font-mono text-[11px] [overflow-wrap:anywhere]">{code}</span> : null}
      {text ? <span className="block truncate text-muted-foreground first-letter:uppercase" title={text}>{text}</span> : null}
    </>
  )
  if (!pushed) return content
  return (
    <Link
      className="-mx-1.5 -my-0.5 block rounded px-1.5 py-0.5 hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring"
      onClick={onNavigate}
      params={params}
      search={{ revision: event.id, comparison: 'push' }}
      title="View changes"
      to="/$owner/$repo/requests/$requestId/changes"
    >
      {content}
    </Link>
  )
}

function eventDotClass(kind: RequestEventResponse['kind']) {
  if (kind === 'RevisionPushed') return 'border-foreground bg-foreground'
  if (kind === 'Merged' || kind === 'AutoMergeFulfilled') return 'border-success bg-success'
  return 'border-border-strong bg-popover'
}
