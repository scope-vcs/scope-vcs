import type { RepoParams } from '@/api/types'
import type { RequestDetailResponse, RequestStackNodeResponse, RequestStackStatus } from '@/api/types.generated'
import { Badge, type BadgeVariant } from '@/components/ui/badge'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { useNavigate, useSearch } from '@tanstack/react-router'
import { ChevronDown, CircleAlert, GitPullRequest } from 'lucide-react'
import { useLayoutEffect, useRef, useState, type CSSProperties } from 'react'
import { useAuth } from '@clerk/tanstack-react-start'
import { loadRequestChildrenForViewer } from '@/routes/-request-state-actions'
import { useRepoLayout, useRepoScope } from '../../repo-detail/repo-layout-context'
import { loadMoreRequestChildren, requestStateIdentity } from './request-state-resource'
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

export function RequestDependency({ detail, params }: { detail: RequestDetailResponse; params: RepoParams }) {
  const { request, stack_navigation: navigation } = detail
  const open = useSearch({ strict: false, select: (search) => search.stack })
  const navigate = useNavigate()
  const workspace = useRequestWorkspace()
  if (!request.change) return null
  const parent = navigation.parent
  const waiting = parent?.kind === 'available' && parent.request.state === 'Open' && request.state === 'Open'
  const alert = ALERTS[request.change.stack_status]
  const warning = alert && alert.label !== requestMergeabilityLabel(request) ? alert : null
  if (!parent && !navigation.children.requests.length && !navigation.children.next_cursor) return null
  return (
    <>
      {parent && (
        <span className="font-medium text-warning-strong">
          {parent.kind === 'available'
            ? <>{waiting ? 'Waiting for' : 'Based on'} <LinkedRequestLink params={params} request={parent.request} stack />{waiting && ' to merge'}</>
            : 'Earlier request unavailable'}
        </span>
      )}
      {warning && <Badge variant={warning.variant}>{warning.label}</Badge>}
      <button aria-expanded={Boolean(open)} className="inline-flex items-center gap-1 py-1 text-[13px] text-muted-foreground hover:text-foreground" onClick={() => void navigate({
        to: '.', search: (current) => ({ ...current, stack: open ? undefined : true }), replace: true, resetScroll: false,
      })} type="button">
        Merge order <ChevronDown aria-hidden className={open ? 'size-3.5 rotate-180' : 'size-3.5'} />
      </button>
      {open && <RequestStackTree detail={detail} error={workspace?.childrenError} params={params} />}
    </>
  )
}

function RequestStackTree({ detail, params, error }: {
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
  const { userId } = useAuth()
  const scope = useRepoScope(useRepoLayout().repo)
  const [loading, setLoading] = useState(false)
  async function more() {
    if (!scope || loading) return
    setLoading(true)
    try {
      const identity = requestStateIdentity(scope, request.id)
      await loadMoreRequestChildren(identity, (cursor, signal) =>
        loadRequestChildrenForViewer({ ...params, request_id: request.id, cursor }, userId ?? null, signal))
    } finally {
      setLoading(false)
    }
  }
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
        <button className="py-2 text-sm hover:underline" disabled={loading} onClick={() => void more()} type="button">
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
