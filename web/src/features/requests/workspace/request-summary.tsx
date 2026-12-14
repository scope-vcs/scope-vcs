import type { RepoParams } from '@/api/types'
import type { RequestQueueItemResponse, RequestSummaryResponse } from '@/api/types.generated'
import { useRepoViews } from '@/features/repo-detail/repo-layout-context'
import { useHydrated } from '@/lib/use-hydrated'
import { useUnixClock } from '@/lib/use-unix-clock'
import { Link } from '@tanstack/react-router'
import { Layers, MessageCircleQuestion } from 'lucide-react'
import { requestMergeabilityLabel, requestStateMark } from '../detail/request-labels'
import { RequestStateMark } from '../detail/request-state-mark'
import { RequestStatusGlyph } from '../detail/request-status-glyph'
import { requestAgeLabel, requestStatusLabel } from './request-workspace-model'
import { nextSteps } from './request-review-model'

export function RequestSummary({ request, actor, params, item, status, selected, stacked, at, onOpen }: {
  request: Pick<RequestSummaryResponse, 'id' | 'handle' | 'title' | 'view'>
  actor?: string | null
  params: RepoParams
  item: RequestQueueItemResponse | null
  status?: string
  selected: boolean
  stacked: boolean
  at: number
  onOpen: () => void
}) {
  const views = useRepoViews()
  const hydrated = useHydrated()
  const now = useUnixClock()
  const label = status ?? (item
    ? item.attention.group === 'unclaimed' ? requestMergeabilityLabel(item.request)
      : item.attention.group === 'needs_you' ? nextSteps[item.next_step] : requestStatusLabel(item, hydrated)
    : null)
  const showState = item && item.attention.group === 'unclaimed'
  const subtitle = label && item?.attention.group !== 'needs_you' && item?.attention.reason !== 'open'
    ? label : [actor, item?.attention.group === 'needs_you' && label].filter(Boolean).join(' · ')
  const target = { to: '/$owner/$repo/requests/$requestId', params: { ...params, requestId: request.id } } as const
  return (
    <div className="review-summary" data-selected={selected || undefined}>
      {showState ? <RequestStateMark mark={requestStateMark(item.request)} className="size-4" />
        : item ? <RequestStatusGlyph className="request-status-glyph" nextStep={item.next_step} state={item.request.state} />
        : <MessageCircleQuestion aria-hidden className="size-4 text-muted-foreground" />}
      <Link
        {...target}
        aria-current={selected ? 'page' : undefined}
        className="review-title"
        onClick={onOpen}
        resetScroll={false}
        search={(current) => ({ view: current.view })}
        title={`${request.handle} · ${request.title} · ${views.name(request.view)} view`}
      >
        {request.title}
      </Link>
      <div className="review-meta">
        <span className="min-w-0 truncate">{subtitle}</span>
        <time dateTime={new Date(at * 1000).toISOString()} suppressHydrationWarning>{requestAgeLabel(at, now, hydrated)}</time>
      </div>
      {stacked && (
        <Link
          {...target}
          aria-label={`Show merge order for ${request.handle}`}
          className="review-layers"
          onClick={onOpen}
          resetScroll={false}
          search={(current) => ({ view: current.view, stack: true })}
          title="Merge order"
        >
          <Layers aria-hidden className="size-3.5" />
        </Link>
      )}
    </div>
  )
}
