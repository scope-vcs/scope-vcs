import type { RepoParams } from '@/api/types'
import type { RequestBacklogPageResponse, RequestQueueItemResponse, RequestQueueNextStep } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { isTypingTarget, overlayIsOpen } from '@/lib/keyboard-target'
import { Link, useNavigate, useRouterState } from '@tanstack/react-router'
import { ArrowLeft, ChevronDown, ChevronRight, ListFilter, PanelLeftClose, PanelLeftOpen } from 'lucide-react'
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { requestAskerName, requestAskOriginLabel } from '../detail/request-detail-model'
import { REQUEST_QUEUE_SECTION_ORDER, type RequestQueuePages } from './request-list-model'
import { groupReviews, nextSteps, reviewGroups, stackMembers, type ReviewGroup, type ReviewSource } from './request-review-model'
import { useRevealSelection } from './use-reveal-selection'
import { useRequestWorkspace } from './request-workspace-context'
import { RequestSummary } from './request-summary'

export function RequestReviewQueue({ pages, asks, params, maintainer, selectedId, children, loading, loadMore, acknowledge, tools, footer, collapsed, onCollapsedChange, searching }: {
  pages?: RequestQueuePages
  asks: RequestBacklogPageResponse | null
  params: RepoParams
  maintainer: boolean
  selectedId?: string
  tools: ReactNode
  footer: ReactNode
  collapsed: boolean
  onCollapsedChange: (value: boolean) => void
  searching: boolean
  children: ReactNode
  loading: boolean
  loadMore: (source: ReviewSource) => void
  acknowledge: (item: RequestQueueItemResponse) => void
}) {
  const [fold, setFold] = useState<Partial<Record<ReviewGroup, boolean>>>({})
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
  const sidebar = useRef<HTMLElement>(null)
  const hidden = collapsed && Boolean(selectedId)

  function open(requestId?: string) {
    const search = (current: { view?: string }) => ({ view: current.view })
    if (requestId) void navigate({ to: '/$owner/$repo/requests/$requestId', params: { ...params, requestId }, search, resetScroll: false })
    else void navigate({ to: '/$owner/$repo/requests', params, search, resetScroll: false })
  }

  const selected = selectedId ? (
    <article className="request-workspace-detail review-entry" inert={leaving} key={selectedId} ref={active}>
      <Link className="review-back" params={params} search={(current) => ({ view: current.view })} to="/$owner/$repo/requests">
        <ArrowLeft aria-hidden className="size-4" /> Requests
      </Link>
      {children}
    </article>
  ) : null
  for (const group of order) {
    const all = groups.get(group)
    if (!all) continue
    const label = reviewGroups[group]
    const needsYou = group === 'needs_you'
    const rows = needsYou && filter ? all.filter(({ item }) => item?.next_step === filter) : all
    const foldedByDefault = !searching && (group === 'done' || group === 'set_aside') && !rows.some(row => row.request.id === selectedId)
    const expanded = !(fold[group] ?? foldedByDefault)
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
    for (const row of rows) {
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
            }}
            params={params}
            request={row.request}
            status={!row.item && row.request.worker ? `${row.request.worker.handle} is working on it` : undefined}
          />
        </article>,
      )
    }
    if (!rows.length) output.push(
      <button className="py-2 text-sm hover:underline" key={group + '-reset'} onClick={() => setFilter('')} type="button">No matches · Show all actions</button>,
    )
  }

  useRevealSelection(sidebar, queueIds.join('|'), selectedId)
  useLayoutEffect(() => {
    const node = active.current
    if (node && node.getBoundingClientRect().top < (node.closest('main')?.getBoundingClientRect().top ?? 0)) {
      node.scrollIntoView({ block: 'start' })
    }
  }, [selectedId])

  useEffect(() => {
    function step(event: KeyboardEvent) {
      if (leaving || event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey || event.isComposing || isTypingTarget(event.target) || overlayIsOpen()) return
      const selected = workspace?.selected
      if (event.key === 'e' && workspace && selected?.attention.can_set_aside) workspace.act({ action: 'settle' })
      else if (event.key === 's' && selected?.attention.can_set_aside) active.current?.querySelector<HTMLButtonElement>('[aria-label^="Snooze request"]')?.click()
      else if (event.key === 'c' && workspace && selected?.attention.can_claim) workspace.act({ action: 'claim' })
      else if (event.key === 'Escape' && selectedId) open()
      else if ((event.key === 'j' || event.key === 'k') && queueIds.length) {
        const index = selectedId ? queueIds.indexOf(selectedId) : -1
        const next = event.key === 'j' ? index + 1 : index < 0 ? queueIds.length - 1 : index - 1
        open(queueIds[(next + queueIds.length) % queueIds.length])
      } else return
      event.preventDefault()
    }
    document.addEventListener('keydown', step)
    return () => document.removeEventListener('keydown', step)
  })

  const cursors = [...REQUEST_QUEUE_SECTION_ORDER, 'asks'] as const
  return (
    <div className="review-split" data-selected={selectedId ? '' : undefined} data-collapsed={hidden || undefined}>
      <aside aria-label="Request queue" className="review-sidebar">
        <div className="review-tools">
          {selectedId && (
            <Button
              aria-expanded={!hidden}
              aria-label={hidden ? 'Show request list' : 'Hide request list'}
              className="review-collapse"
              onClick={() => onCollapsedChange(!hidden)}
              size="icon-sm"
              title={hidden ? 'Show request list' : 'Hide request list'}
              variant="ghost"
            >
              {hidden ? <PanelLeftOpen /> : <PanelLeftClose />}
            </Button>
          )}
          {tools}
        </div>
        <nav aria-label="Requests" aria-busy={loading} className="review-list" ref={sidebar}>
          {output}
          {!output.length && pages && asks && <p className="py-8 text-sm text-muted-foreground">No matching requests.</p>}
          <div className="mt-4 flex flex-wrap gap-2 empty:hidden">
            {cursors.map((source) => (source === 'asks' ? asks : pages?.[source])?.next_cursor && (
              <Button disabled={loading} key={source} onClick={() => loadMore(source)} size="sm" variant="secondary">
                {source === 'asks' ? 'Load more asks' : source === 'set_aside' ? 'Load more waiting and set aside' : `Load more ${source} requests`}
              </Button>
            ))}
          </div>
          {footer}
        </nav>
      </aside>
      {selected ?? <div className="review-empty">Select a request to review it.</div>}
    </div>
  )
}
