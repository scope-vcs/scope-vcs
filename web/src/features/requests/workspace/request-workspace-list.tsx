import type { RepoParams } from '@/api/types'
import type {
  RequestAttentionReason,
  RequestQueueItemResponse,
  RequestQueueSection,
} from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { BlockSkeleton, TextSkeleton } from '@/components/ui/skeleton'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { useHydrated } from '@/lib/use-hydrated'
import { deepEqual } from '@/lib/structural-sharing'
import { useStableCallback } from '@/lib/use-stable-callback'
import { useUnixClock } from '@/lib/use-unix-clock'
import { cn } from '@/lib/utils'
import { Link } from '@tanstack/react-router'
import { Archive, ChevronRight, CirclePlay, Ellipsis, LoaderCircle, Undo2, UserRound, UserRoundMinus } from 'lucide-react'
import { memo, useRef, useState, type CSSProperties } from 'react'
import type { RequestAttentionCommand } from './request-attention-api'
import { RequestStatusGlyph } from '../detail/request-status-glyph'
import { RequestTitleTooltip } from './request-title-tooltip'
import {
  REQUEST_NEXT_STEP_ACTIONS,
  requestAgeLabel,
  requestAttentionStale,
  requestHasNewActivity,
  requestStackParentLabel,
  requestStatusLabel,
} from './request-workspace-model'
import {
  abbreviatedCount,
  diffStatFilesLabel,
  diffStatHasLines,
  diffStatWithChanges,
} from '@/lib/diff-stat'
import { actorHandle } from '../detail/request-actor'
import { authorRecordTriageLabel } from '../detail/request-author-record-model'
import {
  foldStackedRequestRows,
  requestRailRows,
  stackRequestRows,
  type RequestRailRow,
  type RequestStackPlacement,
  type VisibleStackedRequestRow,
} from './request-workspace-stack'
import './request-workspace-stack.css'
import { RequestSnoozeMenu } from './request-snooze-menu'
import { revealWithin } from './use-reveal-selection'

const REQUEST_STACK_FOLD_MS = 100
const REVIEW_REASONS: ReadonlySet<RequestAttentionReason> = new Set(['invited', 'claimed', 'unclaimed', 'claimed_elsewhere'])

export type QueueRow = { item: RequestQueueItemResponse; section: RequestQueueSection }

export type RequestWorkspaceListProps = {
  items: QueueRow[]
  emptyLabel: string
  loading: boolean
  skeleton: boolean
  hasMore: boolean
  onLoadMore: () => void
  onAction: (item: RequestQueueItemResponse, command: RequestAttentionCommand) => void
  onApproveChecks?: (item: RequestQueueItemResponse) => void
  onCustomSnooze: (item: RequestQueueItemResponse) => void
  params: RepoParams
  pendingId: string | null
  selectedId?: string
  rail?: boolean
  hints: boolean
  foldedStacks: ReadonlySet<string>
  onFoldStack: (requestId: string, folded: boolean) => void
}

export function RequestWorkspaceList({
  items,
  emptyLabel,
  loading,
  skeleton,
  hasMore,
  onLoadMore,
  foldedStacks,
  onFoldStack,
  ...rowProps
}: RequestWorkspaceListProps) {
  const [folding, setFolding] = useState<ReadonlyMap<string, ReadonlySet<string>>>(new Map())
  const [revealed, setRevealed] = useState<ReadonlySet<string>>(new Set())
  const foldTimers = useRef(new Map<string, number>())
  const visible = foldStackedRequestRows(stackRequestRows(items), foldedStacks)

  function cancelFold(parent: string) {
    window.clearTimeout(foldTimers.current.get(parent))
    foldTimers.current.delete(parent)
    setFolding((current) => {
      const next = new Map(current)
      next.delete(parent)
      return next
    })
  }

  function toggleStack({ row, descendants }: VisibleStackedRequestRow<QueueRow>) {
    const parent = row.item.request.id
    const ids = new Set(descendants.map(({ item }) => item.request.id))
    if (folding.has(parent)) {
      cancelFold(parent)
      return
    }
    if (foldedStacks.has(parent)) {
      setRevealed(ids)
      onFoldStack(parent, false)
      return
    }
    setFolding((current) => new Map(current).set(parent, ids))
    foldTimers.current.set(parent, window.setTimeout(() => {
      onFoldStack(parent, true)
      cancelFold(parent)
    }, REQUEST_STACK_FOLD_MS))
  }
  const onToggleStack = useStableCallback((parent: string) => {
    const entry = visible.find(({ row }) => row.item.request.id === parent)
    if (entry) toggleStack(entry)
  })
  if (!items.length && skeleton) return <RequestWorkspaceListSkeleton />

  const leavingIds = new Set([...folding.values()].flatMap((ids) => [...ids]))
  let revealOrder = 0
  const railRows = rowProps.rail ? requestRailRows(visible, rowProps.selectedId) : undefined
  const rows = visible.map((entry, index) => {
    const { item, section } = entry.row
    const id = item.request.id
    return (
      <RequestWorkspaceRow
        descendants={entry.descendants.map(({ item }) => item)}
        folded={entry.folded.map(({ item }) => item)}
        item={item}
        key={id}
        leaving={leavingIds.has(id)}
        onToggleStack={onToggleStack}
        placement={entry.placement}
        revealOrder={revealed.has(id) ? revealOrder++ : undefined}
        section={section}
        railRow={railRows?.[index]}
        stackOpen={!foldedStacks.has(id) && !folding.has(id)}
        {...rowProps}
      />
    )
  })
  return (
    <div className="request-workspace-rows">
      {rows}
      {!items.length && (
        <p className="request-workspace-empty">{emptyLabel}</p>
      )}
      {hasMore && (
        <Button
          className="request-workspace-load-more"
          aria-busy={loading}
          disabled={loading}
          onClick={onLoadMore}
          size="sm"
          type="button"
          variant="ghost"
        >
          {loading ? <LoaderCircle className="animate-spin" /> : null}
          Load more
        </Button>
      )}
    </div>
  )
}

export function RequestWorkspaceListSkeleton() {
  return (
    <div className="request-workspace-rows request-workspace-rows--pending">
      {[0, 1, 2].map((index) => (
        <div className="request-workspace-row" key={index}>
          <BlockSkeleton className="request-workspace-row-mark size-4 rounded-full" />
          <div className="request-workspace-row-body">
            <TextSkeleton className="h-[18px]" length="long" size="meta" />
            <TextSkeleton className="mt-[3px] h-[15px]" length="short" size="meta" />
          </div>
        </div>
      ))}
    </div>
  )
}

function revealExpandedRow(row: HTMLElement | null) {
  const panel = row?.closest('.request-workspace-scroll')
  if (row && panel) revealWithin(panel, row)
}

const RequestWorkspaceRow = memo(function RequestWorkspaceRow({
  item,
  section,
  onAction,
  onApproveChecks,
  onCustomSnooze,
  params,
  pendingId,
  selectedId,
  rail,
  placement,
  descendants,
  folded,
  leaving,
  onToggleStack,
  revealOrder,
  railRow,
  stackOpen,
  hints,
}: Pick<RequestWorkspaceListProps, 'hints' | 'onAction' | 'onApproveChecks' | 'onCustomSnooze' | 'params' | 'pendingId' | 'rail' | 'selectedId'> & {
  item: RequestQueueItemResponse
  section: RequestQueueSection
  placement: RequestStackPlacement
  descendants: RequestQueueItemResponse[]
  folded: RequestQueueItemResponse[]
  leaving: boolean
  onToggleStack: (requestId: string) => void
  revealOrder: number | undefined
  railRow: RequestRailRow | undefined
  stackOpen: boolean
}) {
  const hydrated = useHydrated()
  const [showActions, setShowActions] = useState(false)
  const stackPressBounds = useRef<DOMRect | null>(null)
  const { request, attention, author, author_record: authorRecord } = item
  const title = item.approach_title ?? request.title
  const comparison = item.open_approaches > 1
  const checkTriage = comparison ? null : item.check_triage
  const selected = selectedId === request.id
  const pending = pendingId === request.id
  const hot = attention.group === 'needs_you'
  const unread = requestHasNewActivity(item)
  const status = requestStatusLabel(item, hydrated)
  const action = comparison || attention.reason === 'authored' ? undefined : REQUEST_NEXT_STEP_ACTIONS[item.next_step]
  const handle = !comparison && (REVIEW_REASONS.has(attention.reason) || checkTriage?.can_approve) ? actorHandle(author) : null
  const stackParent = requestStackParentLabel(item)
  const canApproveChecks = Boolean(checkTriage?.can_approve && request.change?.head_oid && onApproveChecks)
  const triageRecord = checkTriage?.can_approve && authorRecord ? authorRecordTriageLabel(authorRecord) : null
  const triageDiff = checkTriage?.can_approve ? diffStatWithChanges(request.diff_stat) : null
  const triageRisk = checkTriage?.can_approve
    ? [
        checkTriage.changes_github_workflows && 'Workflows',
        checkTriage.changes_build_scripts && 'Build scripts',
      ].filter(Boolean).join(' · ') || null
    : null
  const triageDiffText = triageDiff
    ? diffStatHasLines(triageDiff)
      ? `+${abbreviatedCount(triageDiff.additions)} −${abbreviatedCount(triageDiff.deletions)}`
      : diffStatFilesLabel(triageDiff.changed_files)
    : null
  const canSetAside = section === 'active' && attention.can_set_aside
  const actions = [
    { action: 'settle', label: 'Set aside', icon: Archive, visible: canSetAside },
    {
      action: 'claim',
      label: 'Claim',
      icon: UserRound,
      visible: section === 'unclaimed' && attention.can_claim,
    },
    {
      action: 'restore',
      label: 'Restore',
      icon: Undo2,
      visible: section === 'set_aside' && attention.can_restore,
    },
    { action: 'release', label: 'Release', icon: UserRoundMinus, visible: attention.can_release },
  ] as const
  const hasActions = !comparison && (canApproveChecks || actions.some(({ visible }) => visible))
  const link = {
    onClick: () => {
      if (!comparison && attention.reason === 'snooze_expired') onAction(item, { action: 'acknowledge' })
    },
    params: { ...params, requestId: request.id },
    preload: false,
    search: (current: { view?: string }) => ({ view: current.view }),
    to: '/$owner/$repo/requests/$requestId',
  } as const
  return (
    <article
      className={cn('request-workspace-row', selected && 'request-workspace-row--selected')}
      data-holds-selection={folded.some(({ request }) => request.id === selectedId) || undefined}
      data-leaving={leaving || undefined}
      data-rail={rail ? '' : undefined}
      data-request-id={request.id}
      data-revealed={revealOrder !== undefined || undefined}
      data-rail-hidden={railRow?.shown === false || undefined}
      data-stack-edge={railRow?.edge}
      ref={showActions ? revealExpandedRow : undefined}
      style={
        {
          '--stack-depth': placement.depth,
          '--reveal-order': revealOrder,
        } as CSSProperties
      }
    >
      <RequestStackLines placement={{ ...placement, children: placement.children && stackOpen }} />
      <Tooltip key={hints ? 'list' : 'rail'} open={hints ? undefined : false}>
        <TooltipTrigger asChild>
          <Link
            {...link}
            aria-hidden="true"
            className="request-workspace-row-mark"
            data-folded-count={folded.length || undefined}
            tabIndex={-1}
          >
            <RequestStatusGlyph className="request-status-glyph" nextStep={item.next_step} state={request.state} />
            {unread && <span className="request-workspace-row-unread" />}
          </Link>
        </TooltipTrigger>
        <TooltipContent suppressHydrationWarning>
          {[status, action].filter(Boolean).join(' · ')}
        </TooltipContent>
      </Tooltip>
      <div className="request-workspace-row-body">
        <div className="request-workspace-row-heading">
          <RequestTitleTooltip disabled={!hints} title={title}>
            {(titleRef) => (
              <Link
                {...link}
                aria-current={selected ? 'page' : undefined}
                className={cn(
                  'request-workspace-row-link text-[13px] leading-[1.35] tracking-[-0.01em]',
                  hot || selected ? 'font-medium text-foreground' : 'text-muted-foreground',
                  unread && 'font-semibold',
                )}
              >
                <span className="request-workspace-row-title" ref={titleRef}>
                  {title}
                </span>
                <span className="sr-only" suppressHydrationWarning>
                  {[handle, triageRecord, triageDiffText, triageRisk, status, action, stackParent].filter(Boolean).map((detail) => `, ${detail}`)}
                </span>
              </Link>
            )}
          </RequestTitleTooltip>
          <RequestRowAge attentionAtUnix={item.attention_at_unix} hot={hot} />
          {hasActions && (
            <button
              aria-expanded={showActions}
              aria-label={`Actions for ${request.title}`}
              className="request-workspace-action-toggle"
              onClick={() => setShowActions(!showActions)}
              type="button"
            >
              <Ellipsis aria-hidden className="size-4" />
            </button>
          )}
          {hasActions && (
            <fieldset className="request-workspace-row-actions">
              <legend className="sr-only">Request {request.id} actions</legend>
              {canApproveChecks && (
                <button
                  aria-label={`Allow CI to run for request ${request.id}`}
                  className="request-workspace-row-action"
                  disabled={pending}
                  onClick={() => onApproveChecks?.(item)}
                  title="Allow CI to run"
                  type="button"
                >
                  <CirclePlay aria-hidden="true" />
                </button>
              )}
              {canSetAside && (
                <RequestSnoozeMenu
                  disabled={pending}
                  onCustomSnooze={() => onCustomSnooze(item)}
                  onSnooze={(until_unix) => onAction(item, { action: 'snooze', until_unix })}
                  requestId={request.id}
                />
              )}
              {actions.map(
                ({ action, label, icon: Icon, visible }) =>
                  visible && (
                    <button
                      aria-label={`${label} request ${request.id}`}
                      className="request-workspace-row-action"
                      disabled={pending}
                      key={action}
                      onClick={() => onAction(item, { action })}
                      title={label}
                      type="button"
                    >
                      <Icon aria-hidden="true" />
                    </button>
                  ),
              )}
            </fieldset>
          )}
        </div>
        <div className="request-workspace-row-meta">
          {comparison && <span aria-hidden="true" className="truncate">{status}</span>}
          {handle && (
            <span className="request-workspace-row-author">
              <span aria-hidden="true">{handle}</span>
            </span>
          )}
          {descendants.length > 0 && (
            <Tooltip>
              <TooltipTrigger asChild>
                <button
                  aria-expanded={stackOpen}
                  aria-label={`${stackOpen ? 'Collapse' : 'Expand'} ${descendants.length} stacked requests`}
                  className="request-workspace-stack-pill"
                  onClick={(event) => {
                    const bounds = stackPressBounds.current
                    stackPressBounds.current = null
                    if (event.detail > 0 && bounds && [bounds, event.currentTarget.getBoundingClientRect()].every(
                      ({ left, right, top, bottom }) =>
                        event.clientX < left || event.clientX > right || event.clientY < top || event.clientY > bottom,
                    )) return
                    onToggleStack(request.id)
                  }}
                  onPointerCancel={() => { stackPressBounds.current = null }}
                  onPointerDown={(event) => {
                    if (event.button !== 0) return
                    event.preventDefault()
                    event.currentTarget.focus({ preventScroll: true })
                    stackPressBounds.current = event.currentTarget.getBoundingClientRect()
                    event.currentTarget.setPointerCapture(event.pointerId)
                  }}
                  type="button"
                >
                  <ChevronRight aria-hidden className={stackOpen ? 'rotate-90' : undefined} />
                  {descendants.length} following
                </button>
              </TooltipTrigger>
              <TooltipContent>
                {descendants.length} stacked {descendants.length === 1 ? 'request' : 'requests'}
              </TooltipContent>
            </Tooltip>
          )}
        </div>
        {(triageRecord ?? triageDiffText ?? triageRisk) && (
          <div aria-hidden="true" className="request-workspace-row-triage">
            {triageRecord ? <span>{triageRecord}</span> : null}
            {triageDiffText ? <span className="tabular-nums">{triageDiffText}</span> : null}
            {triageRisk ? <span className="text-warning-strong">{triageRisk}</span> : null}
          </div>
        )}
      </div>
    </article>
  )
}, deepEqual)

function RequestRowAge({ attentionAtUnix, hot }: { attentionAtUnix: number; hot: boolean }) {
  const hydrated = useHydrated()
  const nowUnix = useUnixClock()
  return (
    <time
      className="request-workspace-row-age"
      data-stale={(hot && requestAttentionStale(attentionAtUnix, nowUnix)) || undefined}
      dateTime={new Date(attentionAtUnix * 1_000).toISOString()}
      suppressHydrationWarning
    >
      {requestAgeLabel(attentionAtUnix, nowUnix, hydrated)}
    </time>
  )
}

function RequestStackLines({ placement: { depth, guides, elbow, children } }: { placement: RequestStackPlacement }) {
  if (!depth && !children) return null
  return (
    <span aria-hidden="true" className="request-workspace-stack">
      {guides.map(({ column, dashed }) => (
        <span data-dashed={dashed || undefined} data-line="pass" key={column} style={{ '--stack-column': column } as CSSProperties} />
      ))}
      {elbow && <span data-line={elbow} style={{ '--stack-column': elbow === 'chain' ? depth : depth - 1 } as CSSProperties} />}
      {children && <span data-line="down" style={{ '--stack-column': depth } as CSSProperties} />}
    </span>
  )
}
