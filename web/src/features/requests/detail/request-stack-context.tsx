import type { RepoParams } from '@/api/types'
import type { RequestDetailResponse, RequestStackNodeResponse, RequestStackStatus } from '@/api/types.generated'
import { Badge, type BadgeVariant } from '@/components/ui/badge'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { useNavigate, useSearch } from '@tanstack/react-router'
import { ChevronDown, CornerDownRight, Layers } from 'lucide-react'
import { useId } from 'react'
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
  const panelId = useId()
  const { request, stack_navigation: navigation } = detail
  const change = request.change
  if (!change) return null
  const { requests, next_cursor: more } = navigation.children
  const hasFollowing = requests.length > 0 || more !== null
  const alert = ALERTS[change.stack_status]
  if (change.base.kind === 'main' && !hasFollowing) return null
  const parent = navigation.parent?.kind === 'available' ? navigation.parent.request : null
  return (
    <section aria-label="Request dependency" className="min-w-0 border-b border-border py-2 text-xs leading-5">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <button aria-controls={panelId} aria-expanded={open} className="request-check-toggle text-[13px] leading-5" onClick={() => void navigate({
          to: '.',
          search: (current) => ({ ...current, stack: open ? undefined : true }),
          replace: true,
          resetScroll: false,
        })} type="button">
          <Layers aria-hidden="true" />
          <span className="truncate">{parent ? `After ${parent.handle}` : 'In stack'}</span>
          <ChevronDown aria-hidden="true" />
        </button>
        {alert && <Badge variant={alert.variant}>{alert.label}</Badge>}
      </div>
      {open && (
        <nav aria-label="Merge order" className="mt-2 max-h-72 overflow-y-auto text-muted-foreground [overflow-wrap:anywhere]" id={panelId}>
          <p className="font-medium">Merge order</p>
          <ol className="ml-1.5 border-l border-border pl-3">
            {navigation.ancestors_unavailable && <li>Earlier requests unavailable</li>}
            {navigation.ancestors.map((node) => (
              <li className="relative py-0.5" key={node.id}>
                <span aria-hidden="true" className="absolute top-[9px] -left-4 size-1.5 rounded-full bg-muted-foreground" />
                <StackLink node={node} params={params} />
              </li>
            ))}
            <li aria-current="page" className="relative py-0.5 font-medium text-foreground" ref={centerInList}>
              <span aria-hidden="true" className="absolute top-2 -left-[17px] size-2 rounded-full bg-foreground" />
              {request.handle} · {request.title}
            </li>
          </ol>
          {hasFollowing && (
            <>
              <p className="mt-1 font-medium">After this request</p>
              <ul aria-label="After this request">
                {requests.map((node) => (
                  <li className="flex items-start gap-1.5 py-0.5" key={node.id}>
                    <CornerDownRight aria-hidden="true" className="mt-1 size-3 shrink-0" />
                    <span><StackLink node={node} params={params} /></span>
                  </li>
                ))}
              </ul>
              {more && onLoadChildren && (
                <button className="py-1 underline-offset-4 hover:text-foreground hover:underline disabled:opacity-50" disabled={childrenLoading} onClick={onLoadChildren} type="button">
                  {childrenLoading ? 'Loading…' : childrenError ? 'Try again' : 'Show more requests'}
                </button>
              )}
            </>
          )}
          {childrenError && <p className="text-danger-strong" role="alert">{childrenError}</p>}
        </nav>
      )}
    </section>
  )
}

function centerInList(node: HTMLElement | null) {
  const list = node?.closest('nav')
  if (!node || !list || list.scrollHeight <= list.clientHeight) return
  const nodeRect = node.getBoundingClientRect()
  const listRect = list.getBoundingClientRect()
  list.scrollTop += nodeRect.top - listRect.top - (list.clientHeight - nodeRect.height) / 2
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
