import type { RepoParams } from '@/api/types'
import type { RequestDetailResponse, RequestStackNodeResponse, RequestStackStatus } from '@/api/types.generated'
import { Badge, type BadgeVariant } from '@/components/ui/badge'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Link, useNavigate, useSearch } from '@tanstack/react-router'
import { ArrowUp, ArrowDown, Layers, ChevronDown, CircleAlert, GitPullRequest } from 'lucide-react'
import { Fragment, useId, useLayoutEffect, useRef, type CSSProperties, type ReactNode } from 'react'
import { shortOid } from '@/lib/short-oid'
import { cn } from '@/lib/utils'
import { useRequestWorkspace } from '../workspace/request-workspace-context'
import { useRevealSelection } from '../workspace/use-reveal-selection'
import { reviewStack } from '../workspace/review-stack'
import { requestMergeabilityLabel } from './request-labels'
import { LinkedRequestLink } from './request-fact-link'
import '../checks/request-checks.css'

const ALERTS: Partial<Record<RequestStackStatus, { label: string; variant: BadgeVariant }>> = {
  parent_extended: { label: 'Earlier request updated', variant: 'info' },
  parent_rewritten: { label: 'Earlier request rewritten', variant: 'warning' },
  parent_closed: { label: 'Earlier request closed', variant: 'danger' },
  ancestor_blocked: { label: 'Earlier request blocked', variant: 'warning' },
  integration_conflict: { label: 'Merge conflict', variant: 'danger' },
  needs_main_update: { label: 'Update from main required', variant: 'warning' },
}

export function RequestStackContext({ detail, params, childrenLoading = false, childrenError = null, onLoadChildren }: {
  detail: RequestDetailResponse
  params: RepoParams
  childrenLoading?: boolean
  childrenError?: string | null
  onLoadChildren?: () => void
}) {
  const open = useSearch({ strict: false, select: (search) => Boolean(search.stack) })
  const navigate = useNavigate()
  const setOpen = (show: boolean) => void navigate({
    to: '.', search: (current) => ({ ...current, stack: show || undefined }), replace: true, resetScroll: false,
  })
  const panelId = useId()
  const { request, stack_navigation: navigation } = detail
  const change = request.change
  if (!change) return null
  const children = navigation.children.requests
  const moreChildren = navigation.children.next_cursor
  const hasChildren = children.length > 0 || Boolean(moreChildren)
  const status = ALERTS[change.stack_status]
  const alert = status?.label === requestMergeabilityLabel(request) ? null : status
  if (change.base.kind === 'main' && change.stack_status === 'main' && !hasChildren) return null
  const parent = navigation.parent?.kind === 'available' ? navigation.parent.request : null
  const pin = change.base.kind === 'request'
    ? [`Pinned at ${shortOid(change.base.head_oid)}`, ...(parent ? [`parent now at ${shortOid(parent.head_oid)}`] : [])]
    : null
  const reason = request.mergeability.status === 'Ready' ? null : request.mergeability.reason
  const onlyChild = children.length === 1 && !moreChildren ? children[0] : null
  return (
    <section aria-label="Request dependency" className="min-w-0 text-xs">
      <div className="flex min-w-0 flex-wrap items-center justify-between gap-x-4 gap-y-1 px-(--app-inset) py-2">
        <div className="flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-1">
          <button aria-controls={panelId} aria-expanded={open} className="request-check-toggle text-[13px] leading-5" onClick={() => setOpen(!open)} type="button">
            <Layers aria-hidden="true" /> Merge order
            <ChevronDown aria-hidden="true" />
          </button>
          {alert ? <Badge variant={alert.variant}>{alert.label}</Badge> : null}
        </div>
        <nav aria-label="Adjacent requests" className="flex min-w-0 items-center gap-1.5 max-sm:-mx-1.5 max-sm:w-[calc(100%+0.75rem)] max-sm:justify-between">
          {parent ? (
            <NeighborLink node={parent} params={params}>
              <ArrowUp aria-hidden="true" className="size-3 shrink-0" />
              <span className="truncate">{parent.title}</span>
            </NeighborLink>
          ) : (
            <span className={NEIGHBOR_CLASS}>
              <ArrowUp aria-hidden="true" className="size-3 shrink-0" />
              {change.base.kind === 'main' ? <span className="font-mono">main</span> : 'Earlier request unavailable'}
            </span>
          )}
          {onlyChild ? (
            <NeighborLink node={onlyChild} params={params}>
              <span className="truncate">{onlyChild.title}</span>
              <ArrowDown aria-hidden="true" className="size-3 shrink-0" />
            </NeighborLink>
          ) : hasChildren ? (
            <button aria-controls={panelId} className={cn(NEIGHBOR_CLASS, 'hover:bg-muted hover:text-foreground')} onClick={() => setOpen(true)} type="button">
              {children.length ? `${children.length}${moreChildren ? '+' : ''} following` : 'Following requests'}
              <ArrowDown aria-hidden="true" className="size-3 shrink-0" />
            </button>
          ) : null}
        </nav>
      </div>
      {open ? (
        <div className="bg-card px-(--app-inset) pt-2 pb-2.5" id={panelId}>
          <RequestStackTree detail={detail} params={params} loading={childrenLoading} error={childrenError} onMore={onLoadChildren} />
          {reason || pin ? (
            <div className="mt-2 flex flex-wrap justify-between gap-x-4 gap-y-1 pt-2 text-muted-foreground">
              {reason ? <p className="first-letter:uppercase">{reason}</p> : null}
              {pin ? <p className="font-mono">{pin.map((part, index) => <Fragment key={part}>{index ? ' · ' : ''}<span className="whitespace-nowrap">{part}</span></Fragment>)}</p> : null}
            </div>
          ) : null}
        </div>
      ) : null}
    </section>
  )
}

const NEIGHBOR_CLASS = 'inline-flex min-w-0 max-w-[14rem] items-center gap-1.5 rounded-md px-1.5 py-0.5 text-muted-foreground max-sm:max-w-[48%]'

function NeighborLink({ children, className = cn(NEIGHBOR_CLASS, 'hover:bg-muted hover:text-foreground'), node, params }: {
  children: ReactNode
  className?: string
  node: RequestStackNodeResponse
  params: RepoParams
}) {
  return (
    <Link className={className} params={{ ...params, requestId: node.id }} search={(current) => ({ view: current.view, stack: current.stack })} title={node.title} to="/$owner/$repo/requests/$requestId">
      {children}
    </Link>
  )
}

function RequestStackTree({ detail, params, error, loading, onMore }: {
  loading: boolean
  onMore?: () => void
  detail: RequestDetailResponse
  params: RepoParams
  error?: string | null
}) {
  const { request, stack_navigation: navigation } = detail
  const rows = reviewStack(detail, useRequestWorkspace()?.pages)
  const panel = useRef<HTMLElement>(null)
  useRevealSelection(panel, rows.map(({ node }) => node.id).join('|'), request.id)
  useLayoutEffect(() => {
    const frame = requestAnimationFrame(() => {
      panel.current?.querySelector('[aria-current="page"]')?.scrollIntoView({ block: 'nearest' })
    })
    return () => cancelAnimationFrame(frame)
  }, [request.id])
  return (
    <nav aria-label="Merge order" className="review-tree" ref={panel}>
      {navigation.ancestors_unavailable && <p className="text-sm text-muted-foreground">Earlier requests unavailable</p>}
      <ol>
        {rows.map(({ node, placement: { depth, guides, elbow, children } }) => {
          const active = node.id === request.id
          const failed = node.mergeability?.status === 'ChecksFailed'
          const Icon = failed ? CircleAlert : GitPullRequest
          return (
            <li key={node.id} data-branch={children || undefined} aria-current={active ? 'page' : undefined} style={{ '--level': depth } as CSSProperties}>
              {guides.map(({ column }) => <span aria-hidden className="review-guide" key={column} style={{ '--column': column } as CSSProperties} />)}
              {elbow && <span aria-hidden className="review-elbow" data-kind={elbow} />}
              <Icon aria-hidden className={failed ? 'text-danger-strong' : undefined} />
              {failed && <span className="sr-only">Checks failed</span>}
              {active ? <span>{node.title}</span> : <LinkedRequestLink params={params} request={node} stack />}
              {node.state !== 'Open' && <span className="text-xs text-muted-foreground">{node.state}</span>}
            </li>
          )
        })}
      </ol>
      {navigation.children.next_cursor && (
        <button className="py-2 text-sm hover:underline" disabled={loading} onClick={onMore} type="button">
          {loading ? 'Loading…' : error ? 'Try again' : 'Show more requests'}
        </button>
      )}
      {error && <p className="text-danger-strong" role="alert">{error}</p>}
    </nav>
  )
}

function StackLink({ node, params }: { node: RequestStackNodeResponse; params: RepoParams }) {
  return (
    <>
      {node.handle} · <LinkedRequestLink params={params} request={node} stack />
      {node.state !== 'Open' && ` · ${node.state}`}
    </>
  )
}

export function RequestStackChoices({ requests, more, params, onClose }: {
  requests: RequestStackNodeResponse[]
  more: boolean
  params: RepoParams
  onClose: () => void
}) {
  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose() }}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>Request merged</DialogTitle>
          <DialogDescription>Choose a request to review next.{more && ' Only loaded requests are shown.'}</DialogDescription>
        </DialogHeader>
        <ul className="space-y-2 [overflow-wrap:anywhere]">
          {requests.map((node) => <li key={node.id}><StackLink node={node} params={params} /></li>)}
        </ul>
      </DialogContent>
    </Dialog>
  )
}
