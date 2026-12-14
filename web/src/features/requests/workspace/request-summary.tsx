import type { RepoParams } from '@/api/types'
import type { RequestQueueItemResponse, RequestSummaryResponse } from '@/api/types.generated'
import { useRepoViews } from '@/features/repo-detail/repo-layout-context'
import { useViewingAs } from '@/features/repo-detail/use-viewing-as'
import { copyText } from '@/lib/clipboard'
import { useHydrated } from '@/lib/use-hydrated'
import { useUnixClock } from '@/lib/use-unix-clock'
import { Link, useRouter } from '@tanstack/react-router'
import { ArrowLeft, Layers, Link2 } from 'lucide-react'
import { requestMergeabilityLabel, type RequestStateMark as Mark } from '../detail/request-labels'
import { RequestStateMark } from '../detail/request-state-mark'
import { RequestStatusGlyph } from '../detail/request-status-glyph'
import { requestAgeLabel, requestStatusLabel } from './request-workspace-model'
import { nextSteps } from './request-review-model'

export function RequestSummary({ request, actor, params, item, mark, status, expanded = false, selected, stacked, at, onOpen }: {
  request: Pick<RequestSummaryResponse, 'id' | 'handle' | 'title' | 'view'>
  actor?: string | null
  params: RepoParams
  item?: RequestQueueItemResponse | null
  mark?: Mark
  status?: string
  expanded?: boolean
  selected?: boolean
  stacked?: boolean
  at: number
  onOpen?: () => void
}) {
  const router = useRouter()
  const views = useRepoViews()
  const { options, select, view: currentView } = useViewingAs()
  const hydrated = useHydrated()
  const now = useUnixClock()
  const target = { to: '/$owner/$repo/requests/$requestId', params: { ...params, requestId: request.id } } as const
  const label = status ?? (item
    ? item.attention.group === 'unclaimed' ? requestMergeabilityLabel(item.request)
      : item.attention.group === 'needs_you' ? nextSteps[item.next_step] : requestStatusLabel(item, hydrated)
    : null)
  const { view } = request
  return (
    <div className="review-summary" data-expanded={expanded || undefined} data-selected={selected ? true : undefined}>
      {expanded ? (
        <>
          <h2 className="review-title">{request.title}</h2>
          <Link
            aria-label="Back to queue"
            className="review-back"
            params={params}
            search={(current) => ({ view: current.view })}
            title="Back to queue"
            to="/$owner/$repo/requests"
          >
            <ArrowLeft aria-hidden className="size-4" />
          </Link>
        </>
      ) : (
        <Link
          {...target}
          aria-current={selected ? 'page' : undefined}
          className="review-title"
          onClick={onOpen}
          resetScroll={false}
          search={(current) => ({ view: current.view, stack: current.stack === false ? false : undefined })}
          title={`${request.handle} · ${request.title}`}
        >
          {request.title}
        </Link>
      )}
      <div className="review-meta">
        {expanded ? (
          <button
            aria-label={`Copy link to ${request.handle}`}
            className="inline-flex items-center gap-1 hover:text-foreground hover:underline"
            onClick={() => void copyText(new URL(router.buildLocation({ ...target, search: {} }).href, window.location.origin).href)}
            title="Copy request link"
            type="button"
          >
            {request.handle}<Link2 aria-hidden="true" className="size-3" />
          </button>
        ) : null}
        {actor && <span className="review-actor" title={actor}>{actor}</span>}
        {expanded && currentView !== view && options.some((option) => option.id === view)
          ? <button className="hover:text-foreground hover:underline" onClick={() => select(view)} type="button">Switch page to {views.name(view)} view</button>
          : <span className="review-view" title={views.name(view)}>{views.name(view)}{expanded && ' view'}</span>}
        {stacked && (
          <Link
            {...target}
            aria-label={`Show stack for ${request.handle}`}
            className="inline-flex items-center gap-1 font-medium text-foreground hover:underline"
            onClick={onOpen}
            resetScroll={false}
            search={(current) => ({ view: current.view, stack: true })}
          >
            <Layers aria-hidden="true" className="size-3.5" /> Stack
          </Link>
        )}
      </div>
      {label && <span className="review-state" data-step={mark === 'ready' ? 'merge' : item?.next_step}>
        {mark ? <RequestStateMark className="size-4" mark={mark} />
          : item ? <RequestStatusGlyph className="request-status-glyph" nextStep={item.next_step} state={item.request.state} />
            : null}
        <span>{label}</span>
      </span>}
      <time dateTime={new Date(at * 1000).toISOString()} suppressHydrationWarning>{requestAgeLabel(at, now, hydrated)}</time>
    </div>
  )
}
