import type { RepoParams } from '@/api/types'
import type { RequestBacklogItemResponse, RequestBacklogPageResponse } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { useHydrated } from '@/lib/use-hydrated'
import { useUnixClock } from '@/lib/use-unix-clock'
import { cn } from '@/lib/utils'
import { Link } from '@tanstack/react-router'
import { LoaderCircle, MessageCircleQuestion } from 'lucide-react'
import { useState } from 'react'
import { requestAsksShown } from '../backlog/request-backlog-model'
import { requestAskerName, requestAskOriginLabel } from '../detail/request-detail-model'
import { requestAgeLabel } from './request-workspace-model'

export function RequestWorkspaceAsks({
  error,
  loadingMore,
  onLoadMore,
  onPin,
  onRetry,
  openTabIds,
  page,
  params,
  selectedId,
}: {
  error: boolean
  loadingMore: boolean
  onLoadMore: () => void
  onPin?: (requestId: string) => void
  onRetry: () => void
  openTabIds?: ReadonlySet<string>
  page: RequestBacklogPageResponse | null
  params: RepoParams
  selectedId: string | undefined
}) {
  const [expanded, setExpanded] = useState(false)
  const loaded = page?.requests ?? []
  const shown = requestAsksShown(loaded, expanded, selectedId)
  const hidden = (page?.total ?? 0) - shown
  return (
    <section aria-labelledby="request-workspace-asks-label" className="request-workspace-asks">
      <h2 className="request-workspace-group-label text-muted-foreground" id="request-workspace-asks-label">
        <span>Asks</span>
        {page ? <span className="tabular-nums">{page.total}</span> : null}
      </h2>
      <div className="request-workspace-rows">
        {loaded.slice(0, shown).map((item) => (
          <RequestWorkspaceAsk
            item={item}
            key={item.id}
            onPin={onPin}
            openInTab={openTabIds?.has(item.id) ?? false}
            params={params}
            selected={item.id === selectedId}
          />
        ))}
        {error && (
          <div
            className="flex items-center gap-2 py-3 pr-4 pl-(--request-workspace-row-inset) text-xs text-danger-strong"
            role="alert"
          >
            <p className="min-w-0 flex-1">Could not load asks. Try again.</p>
            <Button onClick={onRetry} size="sm" type="button" variant="ghost">
              Try again
            </Button>
          </div>
        )}
        {hidden > 0 && (
          <button
            aria-busy={loadingMore}
            className="request-workspace-asks-more"
            disabled={loadingMore}
            onClick={() => {
              if (shown >= loaded.length) onLoadMore()
              setExpanded(true)
            }}
            type="button"
          >
            {loadingMore ? <LoaderCircle aria-hidden="true" className="animate-spin" /> : null}
            Show {hidden} more
          </button>
        )}
      </div>
    </section>
  )
}

function RequestWorkspaceAsk({
  item,
  onPin,
  openInTab,
  params,
  selected,
}: {
  item: RequestBacklogItemResponse
  onPin?: (requestId: string) => void
  openInTab: boolean
  params: RepoParams
  selected: boolean
}) {
  const hydrated = useHydrated()
  const nowUnix = useUnixClock()
  const from = requestAskOriginLabel(item.origin) ?? (item.asker && requestAskerName(item.asker))
  const worker = item.worker && `${item.worker.handle} is making the change`
  const link = {
    onDoubleClick: onPin ? () => onPin(item.id) : undefined,
    params: { ...params, requestId: item.id },
    preload: 'intent',
    search: (current: { view?: string }) => ({ view: current.view }),
    to: '/$owner/$repo/requests/$requestId',
  } as const
  return (
    <article
      className={cn('request-workspace-row request-workspace-ask', selected && 'request-workspace-row--selected')}
      data-open-tab={openInTab || undefined}
      data-request-id={item.id}
    >
      {openInTab && <span aria-hidden="true" className="request-workspace-row-tab" />}
      <Link {...link} aria-hidden="true" className="request-workspace-row-mark" tabIndex={-1}>
        <MessageCircleQuestion className="request-workspace-ask-glyph" />
      </Link>
      <div className="request-workspace-row-body">
        <div className="request-workspace-row-heading">
          <Link
            {...link}
            aria-current={selected ? 'page' : undefined}
            className={cn(
              'request-workspace-row-link text-[13px] leading-[1.35] tracking-[-0.01em]',
              selected ? 'font-medium text-foreground' : 'text-muted-foreground',
            )}
          >
            <span className="request-workspace-row-title" title={item.title}>
              {item.title}
            </span>
            <span className="sr-only">{[`ask ${item.handle}`, worker ?? from, openInTab ? 'open in a tab' : null].filter(Boolean).map((detail) => `, ${detail}`)}</span>
          </Link>
          <time
            className="request-workspace-row-age"
            dateTime={new Date(item.asked_at_unix * 1_000).toISOString()}
            suppressHydrationWarning
          >
            {requestAgeLabel(item.asked_at_unix, nowUnix, hydrated)}
          </time>
        </div>
        <div aria-hidden="true" className="request-workspace-row-meta">
          <span className="tabular-nums">{item.handle}</span>
          {worker ? <span className="request-workspace-ask-worker">{worker}</span> : from && <span>{from}</span>}
        </div>
      </div>
    </article>
  )
}
