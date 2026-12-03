import type { RequestDetailResponse, RequestStackNodeResponse, RequestStackStatus } from '@/api/types.generated'
import { Badge, type BadgeVariant } from '@/components/ui/badge'
import { shortOid } from '@/lib/short-oid'
import { cn } from '@/lib/utils'
import { Link } from '@tanstack/react-router'
import { ArrowDown, ArrowUp, ChevronDown } from 'lucide-react'
import { Fragment, type ReactNode, useId, useState } from 'react'
import '../checks/request-checks.css'

const ALERTS: Partial<Record<RequestStackStatus, { label: string; variant: BadgeVariant }>> = {
  parent_extended: { label: 'Parent extended', variant: 'info' },
  parent_rewritten: { label: 'Parent rewritten', variant: 'warning' },
  parent_closed: { label: 'Parent closed', variant: 'danger' },
  ancestor_blocked: { label: 'Ancestor blocked', variant: 'warning' },
  integration_conflict: { label: 'Integration conflict', variant: 'danger' },
  needs_main_update: { label: 'Update from main required', variant: 'warning' },
}

const MAX_ANCESTOR_PIPS = 6

type StackParams = { owner: string; repo: string }

export function RequestStackContext({ detail, params, childrenLoading = false, childrenError = null, onLoadChildren }: {
  detail: RequestDetailResponse
  params: StackParams
  childrenLoading?: boolean
  childrenError?: string | null
  onLoadChildren?: () => void
}) {
  const [open, setOpen] = useState(false)
  const panelId = useId()
  const { request, stack_navigation: navigation } = detail
  const change = request.change
  if (!change) return null
  const children = navigation.children.requests
  const moreChildren = navigation.children.next_cursor
  const hasChildren = children.length > 0 || Boolean(moreChildren)
  const alert = ALERTS[change.stack_status]
  if (change.base.kind === 'main' && change.stack_status === 'main' && !hasChildren) return null
  const parent = navigation.parent?.kind === 'available' ? navigation.parent.request : null
  const depth = change.stack_depth
  const pin = change.base.kind === 'request'
    ? [`Pinned at ${shortOid(change.base.head_oid)}`, ...(parent ? [`parent now at ${shortOid(parent.head_oid)}`] : [])]
    : null
  const reason = request.mergeability.status === 'Ready' ? null : request.mergeability.reason
  const onlyChild = children.length === 1 && !moreChildren ? children[0] : null
  return (
    <section aria-label="Request dependency" className="min-w-0 border-b border-border text-xs">
      <div className="flex min-w-0 flex-wrap items-center justify-between gap-x-4 gap-y-1 px-(--app-inset) py-2">
        <div className="flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-1">
          <button aria-controls={panelId} aria-expanded={open} className="request-check-toggle text-[13px] leading-5" onClick={() => setOpen(!open)} type="button">
            <span aria-hidden="true" className="flex items-center gap-[3px]">
              {Array.from({ length: Math.min(depth - 1, MAX_ANCESTOR_PIPS) }, (_, index) => (
                <span className="size-[5px] rounded-full bg-muted-foreground" key={index} />
              ))}
              <span className="h-[5px] w-3 rounded-full bg-foreground" />
              {hasChildren ? <span className="size-[5px] rounded-full bg-border-strong" /> : null}
            </span>
            Stack {depth} of {depth + (hasChildren ? 1 : 0)}
            <ChevronDown aria-hidden="true" />
          </button>
          {alert ? <Badge variant={alert.variant}>{alert.label}</Badge> : null}
        </div>
        <nav aria-label="Adjacent requests" className="flex min-w-0 items-center gap-1.5 max-sm:-mx-1.5 max-sm:w-[calc(100%+0.75rem)] max-sm:justify-between">
          {parent ? (
            <StackLink node={parent} params={params}>
              <ArrowUp aria-hidden="true" className="size-3 shrink-0" />
              <span className="truncate">{parent.title}</span>
            </StackLink>
          ) : (
            <span className={NEIGHBOR_CLASS}>
              <ArrowUp aria-hidden="true" className="size-3 shrink-0" />
              {change.base.kind === 'main' ? <span className="font-mono">main</span> : 'Parent unavailable'}
            </span>
          )}
          {onlyChild ? (
            <StackLink node={onlyChild} params={params}>
              <span className="truncate">{onlyChild.title}</span>
              <ArrowDown aria-hidden="true" className="size-3 shrink-0" />
            </StackLink>
          ) : hasChildren ? (
            <button aria-controls={panelId} className={cn(NEIGHBOR_CLASS, 'hover:bg-muted hover:text-foreground')} onClick={() => setOpen(true)} type="button">
              {children.length ? `${children.length}${moreChildren ? '+' : ''} children` : 'Children'}
              <ArrowDown aria-hidden="true" className="size-3 shrink-0" />
            </button>
          ) : null}
        </nav>
      </div>
      {open ? (
        <div className="border-t border-border bg-card px-(--app-inset) pt-2 pb-2.5" id={panelId}>
          <ol aria-label="Stack" className="max-h-72 overflow-y-auto">
            <StackRow dot="main">
              <span className="font-mono text-muted-foreground">main</span>
            </StackRow>
            {navigation.ancestors_unavailable ? (
              <StackRow dot="hidden">
                <span className="text-muted-foreground">Unavailable</span>
              </StackRow>
            ) : null}
            {navigation.ancestors.map((node) => (
              <StackRow dot="ancestor" key={node.id}>
                <StackLink className={PANEL_LINK_CLASS} node={node} params={params}>{node.title}</StackLink>
              </StackRow>
            ))}
            <StackRow dot="current">
              <span aria-current="page" className="font-medium text-foreground" ref={centerInList}>{request.title}</span>
            </StackRow>
            {children.map((node) => (
              <StackRow dot="child" key={node.id}>
                <StackLink className={PANEL_LINK_CLASS} node={node} params={params}>{node.title}</StackLink>
              </StackRow>
            ))}
            {moreChildren && onLoadChildren ? (
              <StackRow dot="hidden">
                <button className="text-muted-foreground underline-offset-4 hover:text-foreground hover:underline disabled:opacity-50" disabled={childrenLoading} onClick={onLoadChildren} type="button">
                  {childrenLoading ? 'Loading…' : childrenError ? 'Retry children' : 'More children'}
                </button>
              </StackRow>
            ) : null}
          </ol>
          {reason || pin ? (
            <div className="mt-2 flex flex-wrap justify-between gap-x-4 gap-y-1 border-t border-border pt-2 text-muted-foreground">
              {reason ? <p className="first-letter:uppercase">{reason}</p> : null}
              {pin ? <p className="font-mono">{pin.map((part, index) => <Fragment key={part}>{index ? ' · ' : ''}<span className="whitespace-nowrap">{part}</span></Fragment>)}</p> : null}
            </div>
          ) : null}
        </div>
      ) : null}
      {childrenError ? <p className="px-(--app-inset) pb-2 text-danger-strong" role="alert">{childrenError}</p> : null}
    </section>
  )
}

const NEIGHBOR_CLASS = 'inline-flex min-w-0 max-w-[14rem] items-center gap-1.5 rounded-md px-1.5 py-0.5 text-muted-foreground max-sm:max-w-[48%]'

const PANEL_LINK_CLASS = 'text-muted-foreground underline-offset-4 hover:text-foreground hover:underline'

const DOTS = {
  main: 'bg-border-strong',
  ancestor: 'bg-muted-foreground',
  current: 'size-2.5 border-2 border-foreground bg-background',
  child: 'border border-muted-foreground bg-background',
  hidden: 'border border-dashed border-muted-foreground bg-background',
}

function centerInList(node: HTMLElement | null) {
  const list = node?.closest('ol')
  if (!node || !list || list.scrollHeight <= list.clientHeight) return
  const nodeRect = node.getBoundingClientRect()
  const listRect = list.getBoundingClientRect()
  list.scrollTop += nodeRect.top - listRect.top - (list.clientHeight - nodeRect.height) / 2
}

function StackRow({ children, dot }: { children: ReactNode; dot: keyof typeof DOTS }) {
  return (
    <li className="group flex min-w-0 gap-2.5">
      <span aria-hidden="true" className="relative flex w-3 shrink-0 justify-center pt-[9px] before:absolute before:inset-y-0 before:left-1/2 before:w-px before:-translate-x-1/2 before:bg-border group-first:before:top-[13px] group-last:before:bottom-auto group-last:before:h-[13px]">
        <span className={cn('relative size-2 rounded-full', DOTS[dot])} />
      </span>
      <span className="min-w-0 py-1 leading-5 break-words">{children}</span>
    </li>
  )
}

function StackLink({ children, className = cn(NEIGHBOR_CLASS, 'hover:bg-muted hover:text-foreground'), node, params }: {
  children: ReactNode
  className?: string
  node: RequestStackNodeResponse
  params: StackParams
}) {
  return (
    <Link className={className} params={{ ...params, requestId: node.id }} search={(current) => ({ view: current.view })} title={node.title} to="/$owner/$repo/requests/$requestId">
      {children}
    </Link>
  )
}
