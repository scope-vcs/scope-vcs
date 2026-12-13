import type { RepoParams } from '@/api/types'
import type { RequestBacklogPageResponse, RequestDetailResponse, RequestQueueItemResponse, RequestQueueNextStep } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { isTypingTarget, overlayIsOpen } from '@/lib/keyboard-target'
import { useNavigate, useRouterState, useSearch } from '@tanstack/react-router'
import { ArrowLeft, ArrowRight, ChevronDown, ChevronRight, ListFilter } from 'lucide-react'
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { requestAskerName, requestAskOriginLabel } from '../detail/request-detail-model'
import { REQUEST_QUEUE_SECTION_ORDER, type RequestQueuePages } from './request-list-model'
import { groupReviews, nextSteps, reviewGroups, reviewPage, stackMembers, type ReviewGroup, type ReviewSource } from './request-review-model'
import { useRequestWorkspace } from './request-workspace-context'
import { RequestStackTree } from '../detail/request-stack-context'
import { reviewStack } from './review-stack'
import { RequestSummary } from './request-summary'

export function RequestReviewQueue({ pages, asks, params, maintainer, selectedId, children, loading, loadMore, acknowledge, detail, childrenError, searching }: {
  pages?: RequestQueuePages
  asks: RequestBacklogPageResponse | null
  params: RepoParams
  maintainer: boolean
  selectedId?: string
  detail?: RequestDetailResponse
  childrenError?: string | null
  searching: boolean
  children: ReactNode
  loading: boolean
  loadMore: (source: ReviewSource) => void
  acknowledge: (item: RequestQueueItemResponse) => void
}) {
  const [page, setPage] = useState<Partial<Record<ReviewGroup, number>>>({})
  const [fold, setFold] = useState<Partial<Record<ReviewGroup, boolean>>>({ done: true, set_aside: true })
  const [filter, setFilter] = useState('')
  const navigate = useNavigate()
  const leaving = useRouterState({
    select: (state) => state.status === 'pending' && state.location.pathname !== state.resolvedLocation?.pathname,
  })
  const workspace = useRequestWorkspace()
  const active = useRef<HTMLElement>(null)
  const groups = groupReviews(pages, asks?.requests ?? [], maintainer)
  const stacked = stackMembers(groups)
  const order = Object.keys(reviewGroups) as ReviewGroup[]
  const output: ReactNode[] = []
  const queueIds: string[] = []
  const stack = useSearch({ strict: false, select: (search) => search.stack })
  const tree = detail ? reviewStack(detail, pages) : []
  const hasStack = Boolean(detail && (tree.length > 1 || detail.stack_navigation.parent !== null || detail.stack_navigation.children.next_cursor))
  const showStack = Boolean(hasStack && (stack ?? !searching))
  const sidebar = useRef<HTMLElement>(null)

  function switchStack(value: boolean) {
    void navigate({ to: '.', search: (current) => ({ ...current, stack: value }), replace: true, resetScroll: false })
  }

  function open(requestId?: string) {
    const search = (current: { view?: string }) => ({ view: current.view, stack: requestId ? stack : undefined })
    if (requestId) void navigate({ to: '/$owner/$repo/requests/$requestId', params: { ...params, requestId }, search, resetScroll: false })
    else void navigate({ to: '/$owner/$repo/requests', params, search, resetScroll: false })
  }

  const selected = selectedId ? (
    <article className="request-workspace-detail review-entry" inert={leaving} key={selectedId} ref={active}>
      {children}
    </article>
  ) : null
  for (const group of order) {
    const all = groups.get(group)
    if (!all) continue
    const label = reviewGroups[group]
    const needsYou = group === 'needs_you'
    const rows = needsYou && filter ? all.filter(({ item }) => item?.next_step === filter) : all
    const { current, start, last, visible: slice, selected: index } = reviewPage(rows, page[group] ?? 0, selectedId)
    const expanded = index >= 0 || !fold[group]
    const Chevron = expanded ? ChevronDown : ChevronRight
    const more = group === 'asks' ? asks?.next_cursor
      : group === 'done' || group === 'unclaimed' ? pages?.[group].next_cursor
        : group === 'set_aside' || group === 'snoozed' ? pages?.set_aside.next_cursor
          : pages?.active.next_cursor ?? (group === 'waiting' && pages?.set_aside.next_cursor)
    const steps = new Set(all.map(({ item }) => item?.next_step))
    output.push(
      <div className="review-section" key={group}>
        <h2>
          <button aria-expanded={expanded} onClick={() => {
            if (index >= 0) open()
            setFold({ ...fold, [group]: expanded })
          }} type="button">
            <span>{label}</span><span className="font-normal text-muted-foreground tabular-nums">{rows.length}{more ? '+' : ''}</span><Chevron className="size-3.5" aria-hidden="true" />
          </button>
        </h2>
        {needsYou && expanded && (steps.size > 1 || filter) && (
          <label className="review-filter">
            <ListFilter aria-hidden="true" className="size-4" />
            {filter ? nextSteps[filter as RequestQueueNextStep] : 'All actions'}
            <ChevronDown aria-hidden="true" className="size-3.5" />
            <select aria-label="Filter Needs you by action" value={filter} onChange={(event) => {
              setFilter(event.target.value)
              setPage({ ...page, needs_you: 0 })
              if (index >= 0) open()
            }}>
              <option value="">All actions ({all.length})</option>
              {Object.entries(nextSteps).map(([step, name]) => steps.has(step as RequestQueueNextStep) || filter === step
                ? <option key={step} value={step}>{name} ({all.filter(({ item }) => item?.next_step === step).length})</option> : null)}
            </select>
          </label>
        )}
      </div>,
    )
    if (!expanded) continue
    queueIds.push(...rows.map((row) => row.request.id))
    for (const row of slice) {
      const actor = row.item ? row.item.author?.handle : row.request.asker ? requestAskerName(row.request.asker) : requestAskOriginLabel(row.request.origin)
      output.push(
        <article className="review-entry" key={row.request.id}>
          <RequestSummary
            actor={actor}
            at={row.item ? row.item.attention_at_unix : row.request.asked_at_unix}
            item={row.item}
            stacked={stacked.has(row.request.id)}
            selected={selectedId === row.request.id}
            onOpen={() => {
              if (row.item?.attention.reason === 'snooze_expired') acknowledge(row.item)
              setPage({ ...page, [group]: current })
              setFold({ ...fold, [group]: false })
            }}
            params={params}
            request={row.request}
            status={!row.item && row.request.worker ? `${row.request.worker.handle} is working on it` : undefined}
          />
        </article>,
      )
    }
    function changePage(n: number) {
      setPage({ ...page, [group]: n })
      if (index >= 0) open()
    }
    if (!rows.length || last > 0) output.push(
      <div className="review-pager" key={`pager-${group}`}>
        {!rows.length && <button onClick={() => setFilter('')} type="button">No matches · Show all actions</button>}
        {last > 0 && <>
          <span aria-live="polite" className="ml-auto">{start + 1}–{start + slice.length} of {rows.length}{more ? '+' : ''}</span>
          <button aria-label={`Previous page of ${label}`} disabled={!current} onClick={() => changePage(current - 1)} type="button"><ArrowLeft /></button>
          <button aria-label={`Next page of ${label}`} disabled={current === last} onClick={() => changePage(current + 1)} type="button"><ArrowRight /></button>
        </>}
      </div>,
    )
  }

  useLayoutEffect(() => {
    const panel = sidebar.current
    const current = panel?.querySelector<HTMLElement>('[aria-current="page"]')
    if (!current || !panel) return
    const revealSelection = () => {
      if (panel.scrollHeight <= panel.clientHeight) return
      const row = current.getBoundingClientRect()
      const bounds = panel.getBoundingClientRect()
      if (row.top < bounds.top || row.bottom > bounds.bottom) {
        panel.scrollTop += row.top - bounds.top - (bounds.height - row.height) / 2
      }
    }
    revealSelection()
    const observer = new ResizeObserver(revealSelection)
    observer.observe(panel)
    return () => observer.disconnect()
  }, [selectedId, showStack, stack, tree.length])

  useLayoutEffect(() => {
    const node = active.current
    if (node && node.getBoundingClientRect().top < (node.closest('main')?.getBoundingClientRect().top ?? 0)) {
      node.scrollIntoView({ block: 'start' })
    }
  }, [selectedId, showStack])

  const navigable = showStack ? tree.map(({ node }) => node.id) : queueIds

  useEffect(() => {
    function step(event: KeyboardEvent) {
      if (leaving || event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey || event.isComposing || isTypingTarget(event.target) || overlayIsOpen()) return
      const selected = workspace?.selected
      if (event.key === 'e' && workspace && selected?.attention.can_set_aside) workspace.act({ action: 'settle' })
      else if (event.key === 's' && selected?.attention.can_set_aside) active.current?.querySelector<HTMLButtonElement>('[aria-label^="Snooze request"]')?.click()
      else if (event.key === 'c' && workspace && selected?.attention.can_claim) workspace.act({ action: 'claim' })
      else if (event.key === 'Escape' && selectedId) open()
      else if ((event.key === 'j' || event.key === 'k') && navigable.length) {
        const index = selectedId ? navigable.indexOf(selectedId) : -1
        const next = event.key === 'j' ? index + 1 : index < 0 ? navigable.length - 1 : index - 1
        open(navigable[(next + navigable.length) % navigable.length])
      } else return
      event.preventDefault()
    }
    document.addEventListener('keydown', step)
    return () => document.removeEventListener('keydown', step)
  })

  const cursors = [...REQUEST_QUEUE_SECTION_ORDER, 'asks'] as const
  return (
    <div className="review-split" data-selected={selectedId ? '' : undefined} data-stack={stack && showStack ? '' : undefined}>
      <aside aria-label="Request queue" aria-busy={loading} className="review-sidebar" ref={sidebar}>
        {hasStack && (
          <div className="review-switch">
            <button aria-pressed={showStack} onClick={() => switchStack(true)} type="button">Stack</button>
            <button aria-pressed={!showStack} onClick={() => switchStack(false)} type="button">All requests</button>
          </div>
        )}
        {showStack && detail ? (
          <RequestStackTree detail={detail} error={childrenError} key={detail.request.id} params={params} rows={tree} />
        ) : (
          <>
            {output}
            {!output.length && pages && asks && <p className="py-8 text-sm text-muted-foreground">No matching requests.</p>}
            <div className="mt-4 flex flex-wrap gap-2 empty:hidden">
              {cursors.map((source) => (source === 'asks' ? asks : pages?.[source])?.next_cursor && (
                <Button disabled={loading} key={source} onClick={() => loadMore(source)} size="sm" variant="secondary">
                  {source === 'asks' ? 'Load more asks' : source === 'set_aside' ? 'Load more waiting and set aside' : `Load more ${source} requests`}
                </Button>
              ))}
            </div>
          </>
        )}
      </aside>
      {selected ?? <div className="review-empty">Select a request to review it.</div>}
    </div>
  )
}
