import type { RepoParams } from '@/api/types'
import type { RequestDetailResponse, RequestStackNodeResponse, RequestStackStatus } from '@/api/types.generated'
import { Badge, type BadgeVariant } from '@/components/ui/badge'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { useNavigate, useSearch } from '@tanstack/react-router'
import { CircleAlert, GitPullRequest, Layers } from 'lucide-react'
import { useState, type CSSProperties } from 'react'
import { useAuth } from '@clerk/tanstack-react-start'
import { loadRequestChildrenForViewer } from '@/routes/-request-state-actions'
import { useRepoLayout, useRepoScope } from '../../repo-detail/repo-layout-context'
import { loadMoreRequestChildren, requestStateIdentity } from './request-state-resource'
import type { reviewStack } from '../workspace/review-stack'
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
  if (!request.change) return null
  const parent = navigation.parent
  const alert = ALERTS[request.change.stack_status]
  const warning = alert && alert.label !== requestMergeabilityLabel(request) ? alert : null
  if (!parent && !navigation.children.requests.length && !navigation.children.next_cursor) return null
  return (
    <div className="review-dependency mt-3 flex flex-wrap items-center gap-x-3 gap-y-1 text-[13px] leading-5">
      {parent && (
        <span className="min-w-0 font-medium text-warning-strong [overflow-wrap:anywhere]">
          {parent.kind === 'available'
            ? <>{parent.request.state === 'Open' ? 'Blocked by' : 'Based on'} <LinkedRequestLink params={params} request={parent.request} stack /></>
            : 'Earlier request unavailable'}
        </span>
      )}
      {warning && <Badge variant={warning.variant}>{warning.label}</Badge>}
      <button aria-expanded={Boolean(open)} className="review-mobile-stack items-center gap-1" onClick={() => void navigate({
        to: '.', search: (current) => ({ ...current, stack: !open }), replace: true,
      })} type="button">
        <Layers aria-hidden className="size-4" />{open ? 'Hide stack' : 'Show stack'}
      </button>
    </div>
  )
}

export function RequestStackTree({ rows, detail, params, error }: {
  rows: ReturnType<typeof reviewStack>
  detail: RequestDetailResponse
  params: RepoParams
  error?: string | null
}) {
  const { request, stack_navigation: navigation } = detail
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
    <nav aria-label="Merge order" className="review-tree">
      <h2>Merge order</h2>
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
