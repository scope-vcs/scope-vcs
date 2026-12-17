import type { RepoParams } from '@/api/types'
import type { RequestDetailResponse, RequestStackNodeResponse, RequestStackStatus } from '@/api/types.generated'
import { Badge, type BadgeVariant } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { useNavigate, useSearch } from '@tanstack/react-router'
import { Layers, ChevronDown, CircleAlert, GitPullRequest } from 'lucide-react'
import { Fragment, useId, useLayoutEffect, useRef, type CSSProperties } from 'react'
import { shortOid } from '@/lib/short-oid'
import { useRequestWorkspaceQueue } from '../workspace/request-workspace-context'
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
    ? [`Pinned at ${shortOid(change.base.head_oid)}`, ...(parent && parent.head_oid !== change.base.head_oid ? [`parent now at ${shortOid(parent.head_oid)}`] : [])]
    : null
  const reason = request.mergeability.status === 'Ready' || request.mergeability.status === 'WaitingForParent'
    ? null
    : request.mergeability.reason
  return (
    <>
      <button aria-label="Merge order" aria-controls={panelId} aria-expanded={open} className="request-check-toggle" onClick={() => setOpen(!open)} type="button">
        <Layers aria-hidden="true" className="request-action-icon" />
        Merge order
        <ChevronDown aria-hidden="true" />
      </button>
      {alert && <Badge variant={alert.variant}>{alert.label}</Badge>}
      {open && (
        <div className="request-inline-panel request-merge-order" id={panelId}>
          <RequestStackTree detail={detail} params={params} loading={childrenLoading} error={childrenError} onMore={onLoadChildren} />
          {reason || pin ? (
            <div className="mt-1 flex flex-wrap items-baseline gap-x-4 gap-y-1 px-1.5 text-xs text-muted-foreground">
              {reason ? <p className="first-letter:uppercase">{reason}</p> : null}
              {pin ? <p>{pin.map((part, index) => <Fragment key={part}>{index ? ' · ' : ''}<span className="whitespace-nowrap">{part}</span></Fragment>)}</p> : null}
            </div>
          ) : null}
        </div>
      )}
    </>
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
  const rows = reviewStack(detail, useRequestWorkspaceQueue()?.pages)
  const panel = useRef<HTMLElement>(null)
  useRevealSelection(panel, 'open', request.id)
  useLayoutEffect(() => {
    if (!window.matchMedia('(max-width: 700px)').matches) return
    const frame = requestAnimationFrame(() => panel.current?.scrollIntoView({ block: 'nearest' }))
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
    <section aria-label="Request merged" className="mx-(--app-inset) mb-4 rounded-md bg-muted p-3 text-sm">
      <div className="flex items-center justify-between gap-2">
        <h2 className="font-medium">Request merged</h2>
        <Button onClick={onClose} size="sm" variant="ghost">Dismiss</Button>
      </div>
      Choose a request to review next.{more && ' Only loaded requests are shown.'}
      <ul className="mt-2 space-y-2 [overflow-wrap:anywhere]">
        {requests.map((node) => <li key={node.id}><StackLink node={node} params={params} /></li>)}
      </ul>
    </section>
  )
}
