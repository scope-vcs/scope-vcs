import type { RepoParams } from '@/api/types'
import type {
  RequestQueueItemResponse,
  RequestQueuePageResponse,
  RequestQueueSection,
} from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { TextSkeleton } from '@/components/ui/skeleton'
import { TooltipProvider } from '@/components/ui/tooltip'
import { overlayIsOpen } from '@/lib/keyboard-target'
import { ChevronRight, CircleAlert, CircleCheck, ListFilter, PanelLeftClose, PanelLeftOpen, SearchX, X } from 'lucide-react'
import {
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  type ComponentProps,
  type FocusEvent,
  type MouseEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from 'react'
import { REQUEST_QUEUE_SECTION_ORDER, requestQueueSelectionId, type RequestQueuePages } from './request-list-model'
import { RequestWorkspaceAsks } from './request-workspace-asks'
import {
  RequestWorkspaceList,
  RequestWorkspaceListSkeleton,
  type QueueRow,
  type RequestWorkspaceListProps,
} from './request-workspace-list'
import {
  REQUEST_ATTENTION_GROUP_LABELS,
  REQUEST_ATTENTION_GROUP_ORDER,
  requestAgeLabel,
  requestStatusLabel,
  type RequestAttentionGroup,
} from './request-workspace-model'
import { RequestRailHint, type RailHint, type RailHintRequest } from './request-workspace-rail-hint'
import {
  foldStackedRequestRows,
  requestRailRows,
  requestStackMembers,
  stackRequestRows,
} from './request-workspace-stack'
import { useRevealSelection } from './use-reveal-selection'
import { useRequestKeyboard } from '../detail/use-request-keyboard'
import './request-workspace-sidebar.css'
import './request-workspace-rail.css'

const RAIL_HINT_GRACE_MS = 250

const FOLDED_LABELS = {
  needs_you: 'need you',
  waiting: 'waiting',
  unclaimed: 'unclaimed',
  set_aside: 'set aside',
} as const

const EMPTY_LABELS: Record<RequestAttentionGroup, string> = {
  needs_you: 'You’re caught up.',
  waiting: 'Nothing waiting on others.',
  unclaimed: 'Every request has a maintainer.',
  set_aside: 'Nothing set aside.',
  done: 'No closed or merged requests.',
}

export function RequestWorkspaceSidebar({
  asks,
  asksPending,
  pages,
  collapsed,
  onCollapsedChange,
  loading,
  skeleton,
  error,
  actionError,
  maintainer,
  onRetry,
  onLoadMore,
  onAction,
  onApproveChecks,
  onCustomSnooze,
  params,
  pendingId,
  selectedId: requestId,
  focus,
  onFocusToggle,
  onHide,
  onRailOpen,
  search,
  searching = false,
  create,
  footer,
}: Pick<
  RequestWorkspaceListProps,
  'loading' | 'skeleton' | 'onAction' | 'onApproveChecks' | 'onCustomSnooze' | 'pendingId' | 'selectedId'
> & {
  asks?: Omit<ComponentProps<typeof RequestWorkspaceAsks>, 'params' | 'selectedId' | 'queued'>
  asksPending?: boolean
  focus: boolean
  onFocusToggle: () => void
  onHide: () => void
  onRailOpen?: () => void
  pages: RequestQueuePages | undefined
  collapsed: boolean
  onCollapsedChange: (collapsed: boolean) => void
  error: string | null
  onRetry: () => void
  actionError: string | null
  maintainer: boolean | null
  onLoadMore: (section: RequestQueueSection) => void
  params: RepoParams
  search?: ReactNode
  searching?: boolean
  create?: ReactNode
  footer?: ReactNode
}) {
  const aside = useRef<HTMLElement>(null)

  const [open, setOpen] = useState(false)
  const [closing, setClosing] = useState(false)
  const [hint, setHint] = useState<{ key: string; left: number; top: number; now: number } | null>(null)
  const [foldedStacks, setFoldedStacks] = useState<ReadonlySet<string>>(new Set())
  const hintClosing = useRef<number | undefined>(undefined)
  useEffect(() => () => window.clearTimeout(hintClosing.current), [])
  const state = collapsed ? (open ? 'open' : 'closed') : 'pinned'
  const openRail = useCallback(() => {
    setOpen(true)
    setClosing(false)
    onRailOpen?.()
  }, [onRailOpen])
  const togglePinned = useCallback(() => {
    setHint(null)
    setOpen(false)
    setClosing(false)
    onCollapsedChange(!collapsed)
  }, [collapsed, onCollapsedChange])
  const toggleFocus = useCallback(() => {
    setHint(null)
    setOpen(false)
    setClosing(false)
    onFocusToggle()
  }, [onFocusToggle])
  const close = useCallback(() => {
    setClosing(true)
    if (document.activeElement instanceof HTMLElement && aside.current?.contains(document.activeElement))
      document.activeElement.blur()
  }, [])
  const toggle = state === 'open' ? close : togglePinned
  useEffect(() => {
    if (!closing) return
    let current = true
    const slides = aside.current?.getAnimations().filter(
      (animation) => animation instanceof CSSTransition && animation.transitionProperty === 'width',
    )
    Promise.all(slides?.map((slide) => slide.finished) ?? []).then(
      () => {
        if (!current) return
        setOpen(false)
        setClosing(false)
      },
      () => {},
    )
    return () => {
      current = false
    }
  }, [closing])
  useEffect(() => {
    if (state !== 'open' || closing) return
    function outside(event: PointerEvent) {
      if (!aside.current?.contains(event.target as Node)) close()
    }
    function escape(event: KeyboardEvent) {
      if (event.key !== 'Escape') return
      if (overlayIsOpen()) return
      event.preventDefault()
      event.stopPropagation()
      close()
    }
    document.addEventListener('pointerdown', outside)
    document.addEventListener('keydown', escape, true)
    return () => {
      document.removeEventListener('pointerdown', outside)
      document.removeEventListener('keydown', escape, true)
    }
  }, [close, closing, state])
  function click(event: MouseEvent) {
    const target = event.target as Element
    setHint(null)
    if ((state === 'closed' || closing) && !target.closest('a, button')) openRail()
    else if (state === 'open' && target.closest('a')) close()
  }
  function keepHint() {
    window.clearTimeout(hintClosing.current)
  }
  function leaveHint(event: ReactPointerEvent) {
    keepHint()
    if (!(hinted && 'stack' in hinted && hinted.stack)) return setHint(null)
    const handle =
      event.relatedTarget instanceof Element && event.relatedTarget.closest('.request-workspace-resize-handle')
    if (handle) handle.addEventListener('pointerleave', closeHintAfterGrace, { once: true })
    else closeHintAfterGrace()
  }
  function closeHintAfterGrace() {
    keepHint()
    hintClosing.current = window.setTimeout(() => setHint(null), RAIL_HINT_GRACE_MS)
  }
  function showHint(event: ReactPointerEvent | FocusEvent) {
    keepHint()
    const over = event.target as Element
    if (over.closest('[popover]')) return setHint(null)
    if (over.closest('.request-workspace-rail-hint')) return
    const target = over.closest<HTMLElement>('[data-rail-hint], .request-workspace-row[data-rail]')
    const travelingToStack =
      'pointerType' in event &&
      hinted !== undefined &&
      'stack' in hinted &&
      hinted.stack &&
      target?.dataset.requestId !== undefined &&
      !over.closest('.request-workspace-row-mark')
    if (travelingToStack) return
    const anchor = target?.dataset.railHint ? target : target?.querySelector('.request-workspace-row-mark')
    const key = target?.dataset.railHint ?? target?.dataset.requestId
    if (state !== 'closed' || !key || !anchor) return setHint(null)
    const { top, height } = anchor.getBoundingClientRect()
    setHint({
      key,
      left: event.currentTarget.getBoundingClientRect().right + 3,
      top: top + height / 2,
      now: Math.floor(Date.now() / 1000),
    })
  }

  const selectedId = requestQueueSelectionId(pages, requestId)
  const common = {
    loading,
    skeleton,
    onAction,
    onApproveChecks,
    onCustomSnooze,
    params,
    pendingId,
    selectedId,
    hints: state !== 'closed',
    foldedStacks,
    onFoldStack: (requestId: string, folded: boolean) =>
      setFoldedStacks((current) => {
        const next = new Set(current)
        if (folded) next.add(requestId)
        else next.delete(requestId)
        return next
      }),
  }
  const rows = (section: RequestQueueSection): QueueRow[] =>
    pages?.[section].requests.map((item) => ({ item, section })) ?? []
  const allRows = REQUEST_QUEUE_SECTION_ORDER.flatMap(rows)
  const queued = new Map(allRows.map((row) => [row.item.request.id, row]))
  const grouped = groupRows(allRows)
  const scroll = useRef<HTMLDivElement>(null)
  const ready = pages && !asksPending
  useRevealSelection(scroll, state, ready ? selectedId : undefined)
  const emptySearch = searching && pages && !allRows.length && !asksPending && !asks?.page?.total && !asks?.error && !error
  useRequestKeyboard({
    focus,
    onAction,
    onCollapseToggle: toggle,
    onFocusToggle: toggleFocus,
    rows: queued,
    selectedId: requestId,
  })
  const activeHasMore = Boolean(pages?.active.next_cursor)
  const activeCount = (value: number) => pages ? `${value}${activeHasMore ? '+' : ''}` : null
  const needsYou = grouped.needs_you
  const needsYouCount = needsYou.filter(({ item }) => item.attention.group === 'needs_you').length
  const caughtUp = !searching && Boolean(pages) && !skeleton && needsYou.length === 0 && !activeHasMore
  const current = state === 'closed' || closing
    ? allRows.find((row) => row.item.request.id === selectedId && !needsYou.includes(row))
    : undefined
  const moved = (items: QueueRow[]) => Number(current !== undefined && items.includes(current))
  const waiting = grouped.waiting.filter((row) => row !== current)
  const waitingCount = activeCount(grouped.waiting.length - moved(grouped.waiting))
  const disclosures = [
    ...(maintainer
      ? [
          {
            group: 'waiting',
            section: 'active',
            label: REQUEST_ATTENTION_GROUP_LABELS.waiting,
            count: waitingCount,
            emptyLabel: EMPTY_LABELS.waiting,
          } as const,
        ]
      : []),
    ...(maintainer ? (['unclaimed', 'set_aside', 'done'] as const) : (['done'] as const)).map(
      (group) => ({
        group,
        section: group,
        label: REQUEST_ATTENTION_GROUP_LABELS[group],
        count: pages ? count(pages[group], moved(grouped[group])) : null,
        emptyLabel: EMPTY_LABELS[group],
      }),
    ),
  ]
  const shownDisclosures = disclosures.filter(({ count }) => count !== null && count !== '0')
  const stackedNeedsYou = stackRequestRows(needsYou)
  const visibleNeedsYou = foldStackedRequestRows(stackedNeedsYou, foldedStacks)
  const railRows = requestRailRows(visibleNeedsYou, selectedId)
  const railed = visibleNeedsYou.filter((_, index) => railRows[index]?.shown).map(({ row }) => row)
  const foldedGroups = (Object.keys(FOLDED_LABELS) as (keyof typeof FOLDED_LABELS)[])
    .map((group) => ({
      group,
      count: grouped[group].filter((row) => row !== current && !railed.includes(row)).length,
    }))
    .filter(({ count }) => count > 0)
  const folded = foldedGroups.reduce((total, { count }) => total + count, 0)
  const railError = error ?? actionError
  const hinted = hint && state === 'closed' ? railHint(hint.key, hint.now) : undefined
  function railHint(key: string, now: number): RailHint | undefined {
    if (key === 'error' && railError) return {
      title: error ? 'Could not load requests' : 'Could not update request',
      details: [error ? 'Show error and retry' : 'Show error'],
    }
    if (key === 'filter') return { title: emptySearch ? 'No matching requests' : 'Filter active', details: ['Show request filter'] }
    if (key === 'needs-you') {
      const count = activeCount(needsYouCount)
      return {
        title: count === null ? REQUEST_ATTENTION_GROUP_LABELS.needs_you : `${REQUEST_ATTENTION_GROUP_LABELS.needs_you} · ${count}`,
        details: caughtUp ? [EMPTY_LABELS.needs_you] : [],
      }
    }
    if (key === 'folded')
      return {
        title: `${folded} more`,
        details: foldedGroups.map(({ group, count }) => `${count} ${FOLDED_LABELS[group]}`),
      }
    const row = allRows.find((row) => row.item.request.id === key)
    if (!row) return undefined
    const line = (item: RequestQueueItemResponse, depth: number): RailHintRequest => ({
      id: item.request.id,
      title: item.request.title,
      nextStep: item.next_step,
      state: item.request.state,
      status: requestStatusLabel(item, true),
      age: item.request.id === key ? requestAgeLabel(item.attention_at_unix, now, true) : undefined,
      depth,
      hovered: item.request.id === key,
    })
    const stack = requestStackMembers(stackedNeedsYou, key)
    if (stack.length) return { requests: stack.map(({ row, depth }) => line(row.item, depth)), stack: true }
    return { requests: [line(row.item, 0)], stack: false }
  }
  return (
    <aside
      aria-label="Requests workspace"
      className="request-workspace-sidebar"
      data-closing={closing || undefined}
      data-state={state}
      onBlur={(event) => {
        if (!event.relatedTarget?.closest('.request-workspace-rail-hint')) setHint(null)
      }}
      onClick={click}
      onFocus={showHint}
      onPointerLeave={leaveHint}
      onPointerOver={showHint}
      ref={aside}
    >
      <div className="request-workspace-sidebar-inner">
        <div className="request-workspace-sidebar-tools">
          {search}
          {create && <div className="request-workspace-create">{create}</div>}
          <Button
            aria-label={state === 'closed' ? 'Expand requests sidebar' : 'Collapse requests sidebar'}
            className="request-workspace-sidebar-toggle text-muted-foreground"
            onClick={toggle}
            size="icon-sm"
            title={state === 'closed' ? 'Expand requests sidebar' : 'Collapse requests sidebar'}
            type="button"
            variant="ghost"
          >
            {state === 'closed' ? <PanelLeftOpen aria-hidden="true" /> : <PanelLeftClose aria-hidden="true" />}
          </Button>
          <Button aria-label="Hide sidebar" className="request-workspace-dismiss text-muted-foreground" onClick={onHide} size="icon-sm" title="Hide sidebar" variant="ghost">
            <X aria-hidden="true" />
          </Button>
        </div>
        {state === 'closed' && railError && (
          <button
            aria-label="Show request error"
            className="request-workspace-rail-more"
            data-rail-hint="error"
            onClick={openRail}
            type="button"
          >
            <CircleAlert aria-hidden className="size-4 text-danger-strong" />
            <span className="sr-only" role="alert">{railError}</span>
          </button>
        )}
        {error && (
          <div className="request-workspace-notice" role="alert">
            <p>{error}</p>
            <Button onClick={onRetry} size="sm" type="button" variant="ghost">Try again</Button>
          </div>
        )}
        {actionError && (
          <div className="request-workspace-notice" role="alert">
            <p>{actionError}</p>
          </div>
        )}
        <TooltipProvider disableHoverableContent>
          {hint && hinted && (
            <RequestRailHint hint={hinted} key={hint.key} left={hint.left} params={params} top={hint.top} />
          )}
          <div aria-busy={loading} className="request-workspace-scroll" ref={scroll}>
            {state === 'closed' && searching && !error && (
              <button aria-label="Show request filter" className="request-workspace-rail-more" data-rail-hint="filter" onClick={openRail} type="button">
                {emptySearch ? <SearchX aria-hidden className="size-4" /> : <ListFilter aria-hidden className="size-4" />}
              </button>
            )}
            {error && !pages ? null : maintainer === null ? (
              <section className="request-workspace-needs-you">
                <h2 aria-hidden="true" className="request-workspace-group-label">
                  <span className="request-workspace-group-name">
                    <TextSkeleton length="short" size="meta" />
                  </span>
                  <GroupCount count={null} />
                </h2>
                <RequestWorkspaceListSkeleton />
              </section>
            ) : (
              <>
                {emptySearch && <p className="request-workspace-empty">No matching requests.</p>}
                {((maintainer && !searching) || needsYou.length > 0) && (
                  <section className="request-workspace-needs-you">
                    <h2 className="request-workspace-group-label" data-rail-hint="needs-you">
                      <span className="request-workspace-group-name">{REQUEST_ATTENTION_GROUP_LABELS.needs_you}</span>
                      {caughtUp && (
                        <CircleCheck aria-hidden="true" className="request-workspace-rail-caught-up" />
                      )}
                      <GroupCount count={activeCount(needsYouCount)} />
                    </h2>
                    <RequestWorkspaceList
                      {...common}
                      emptyLabel={EMPTY_LABELS.needs_you}
                      hasMore={activeHasMore && grouped.waiting.length === 0}
                      items={needsYou}
                      onLoadMore={() => onLoadMore('active')}
                      rail
                    />
                  </section>
                )}
                {current && (
                  <section aria-label="Open request" className="request-workspace-current">
                    <RequestWorkspaceList
                      {...common}
                      emptyLabel=""
                      hasMore={false}
                      items={[current]}
                      onLoadMore={() => {}}
                      rail
                    />
                  </section>
                )}
                {state === 'closed' && folded > 0 && (
                  <button
                    aria-label={`Show ${folded} more requests`}
                    className="request-workspace-rail-more"
                    data-rail-hint="folded"
                    onClick={openRail}
                    type="button"
                  >
                    {folded > 99 ? '99+' : `+${folded}`}
                  </button>
                )}
                {!maintainer && (waiting.length > 0 || (!searching && needsYou.length === 0)) && (
                  <section className="request-workspace-open">
                    <h2 className="request-workspace-group-label">
                      <span className="request-workspace-group-name">Open</span>
                      <GroupCount count={waitingCount} />
                    </h2>
                    <RequestWorkspaceList
                      {...common}
                      emptyLabel={EMPTY_LABELS.needs_you}
                      hasMore={activeHasMore}
                      items={waiting}
                      onLoadMore={() => onLoadMore('active')}
                    />
                  </section>
                )}
                {asks && !skeleton && (
                  <RequestWorkspaceAsks {...asks} params={params} queued={queued} selectedId={selectedId} />
                )}
                <div className="request-workspace-disclosures" hidden={!shownDisclosures.length || asksPending}>
                  {shownDisclosures.map(({ group, section, label, count, emptyLabel }) => (
                    <RequestWorkspaceDisclosure
                      count={count}
                      key={group}
                      label={label}
                      reveal={grouped[group].some(({ item }) => searching || item.request.id === selectedId)}
                    >
                      <RequestWorkspaceList
                        {...common}
                        emptyLabel={emptyLabel}
                        hasMore={Boolean(pages?.[section].next_cursor)}
                        items={grouped[group].filter((row) => row !== current)}
                        onLoadMore={() => onLoadMore(section)}
                      />
                    </RequestWorkspaceDisclosure>
                  ))}
                </div>
              </>
            )}
          </div>
        </TooltipProvider>
        {footer && <div className="request-workspace-footer">{footer}</div>}
      </div>
    </aside>
  )
}

function groupRows(rows: QueueRow[]) {
  return Object.fromEntries(
    REQUEST_ATTENTION_GROUP_ORDER.map((group) => [
      group,
      stackRequestRows(rows.filter((row) => row.item.attention.stack_group === group)).map(({ row }) => row),
    ]),
  ) as Record<RequestAttentionGroup, QueueRow[]>
}

function RequestWorkspaceDisclosure({
  children,
  count,
  label,
  reveal,
}: {
  reveal: boolean
  children: ReactNode
  count: string | null
  label: string
}) {
  const [open, setOpen] = useState(reveal)
  const [lastReveal, setLastReveal] = useState(reveal)
  if (lastReveal !== reveal) {
    setLastReveal(reveal)
    if (reveal) setOpen(true)
  }
  const id = useId()
  return (
    <section className="request-workspace-disclosure">
      <h2 className="m-0">
        <button
          aria-controls={id}
          aria-expanded={open}
          className="request-workspace-group-label request-workspace-group-toggle"
          onClick={() => setOpen(!open)}
          type="button"
        >
          <ChevronRight aria-hidden="true" className="request-workspace-group-chevron" />
          <span className="request-workspace-group-name">{label}</span>
          <GroupCount count={count} />
        </button>
      </h2>
      <div hidden={!open} id={id}>
        {children}
      </div>
    </section>
  )
}

function count(page: RequestQueuePageResponse, moved: number) {
  return `${page.requests.length - moved}${page.next_cursor ? '+' : ''}`
}

function GroupCount({ count }: { count: string | null }) {
  return (
    <span className="request-workspace-group-count">
      {count ?? <TextSkeleton length="tiny" size="meta" />}
    </span>
  )
}
