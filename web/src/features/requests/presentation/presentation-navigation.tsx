import { Link } from '@tanstack/react-router'
import { ArrowLeft, CirclePlay, Ellipsis, FileText, GitPullRequest, Maximize2, MessageSquare, PanelLeft, PanelsTopLeft, Square } from 'lucide-react'
import { useCallback, useSyncExternalStore, type ReactNode } from 'react'
import type { RepoParams } from '@/api/types'
import type { RequestSummaryResponse } from '@/api/types.generated'
import { RelativeTimestamp } from '@/components/timestamp'
import { Button } from '@/components/ui/button'
import { Popover } from '@/components/ui/popover'
import { useRepoLayout } from '../../repo-detail/repo-layout-context'
import { useRequestState } from '../detail/request-state-context'
import { requestDiscussionCacheKey, requestDiscussionResource } from '../discussion/request-discussion-cache'
import { useRequestWorkspace } from '../workspace/request-workspace-context'

function DiscussionCount({ requestId }: { requestId: string }) {
  const { scope, viewerId } = useRequestState()
  const key = requestDiscussionCacheKey({ requestId, viewerId: viewerId ?? 'anonymous', repoId: scope })
  const subscribe = useCallback((listener: () => void) => requestDiscussionResource.subscribe(key, listener), [key])
  const { value } = useSyncExternalStore(subscribe, () => requestDiscussionResource.getSnapshot(key), requestDiscussionResource.getServerSnapshot)
  if (!value) return <span aria-hidden className="min-w-[2ch]" />
  const { byId, nextCursor } = value.collection
  let count = 0
  for (const item of byId.values()) {
    if (!item.pending) count += 1 + item.reply_count
  }
  return <span className="min-w-[2ch] text-left tabular-nums">{count}{nextCursor && '+'}</span>
}

export function PresentationNavigation({
  author, params, request, standard, toggleView, enlargeDemo, stopDemo, onDiscussion, discussionOpen,
}: {
  author: ReactNode
  params: RepoParams
  request: RequestSummaryResponse
  standard: boolean
  toggleView?: () => void
  enlargeDemo?: () => void
  stopDemo?: () => void
  onDiscussion: () => void
  discussionOpen: boolean
}) {
  const workspace = useRequestWorkspace()
  const { repo } = useRepoLayout()
  const readsChange = request.change && request.permissions.can_read_change
  return (
    <nav className="presentation-navigation" aria-label="Request navigation">
      <Button asChild className="-ml-2.5 mr-auto text-[12.5px] pointer-coarse:min-h-11" size="sm" variant="ghost">
        <Link params={params} search={(current) => ({ view: current.view })} to="/$owner/$repo/requests">
          <ArrowLeft aria-hidden className="size-4" /> Requests
        </Link>
      </Button>
      {!standard && (
        <>
          {author && <span className="presentation-byline">
            <span>Author presentation</span>
            <span className="truncate" title={typeof author === 'string' ? author : undefined}>{author}</span>
            <RelativeTimestamp value={request.submitted_at_unix ?? request.created_at_unix} />
          </span>}
          {enlargeDemo && (
            <Button aria-label="Enlarge demo" className="pointer-coarse:min-h-11" onClick={enlargeDemo} size="icon-sm" title="Enlarge demo" variant="ghost">
              <Maximize2 />
            </Button>
          )}
          <Button
            aria-expanded={discussionOpen}
            aria-label="Discussion"
            className="gap-1.5 px-1.5 text-xs pointer-coarse:min-h-11"
            onClick={onDiscussion}
            size="sm"
            title="Discussion"
            variant="ghost"
          >
            <MessageSquare className="size-[15px]" />
            <DiscussionCount requestId={request.id} />
          </Button>
        </>
      )}
      {!toggleView && workspace && !workspace.sidebarVisible && (
        <Button
          aria-label="Show sidebar"
          className="max-[700px]:hidden"
          onClick={workspace.toggleSidebar}
          size="icon-sm"
          title="Show sidebar"
          variant="ghost"
        >
          <PanelLeft />
        </Button>
      )}
      {toggleView && (
        <Popover
          className="presentation-options"
          label="Request options"
          renderTrigger={props => (
            <Button {...props} aria-label="More options" className="-mr-2 pointer-coarse:min-h-11" size="icon-sm" variant="ghost" title="More options">
              <Ellipsis />
            </Button>
          )}
          renderPanel={close => (
            <>
              <button type="button" onClick={() => { close(); toggleView() }}>
                {standard ? <><PanelsTopLeft /> Author presentation</> : <><FileText /> Standard view</>}
              </button>
              {readsChange && (
                <Link params={{ ...params, requestId: request.id }} search={current => ({ view: current.view })} to="/$owner/$repo/requests/$requestId/changes" onClick={close}>
                  <GitPullRequest /> Changes
                </Link>
              )}
              {repo.access.actor !== 'Public' && (
                <Link params={params} search={current => ({ view: current.view })} to="/$owner/$repo/runs" onClick={close}>
                  <CirclePlay /> Runs
                </Link>
              )}
              {workspace && (
                <button className="sidebar-toggle" type="button" onClick={() => { close(); workspace.toggleSidebar() }}>
                  <PanelLeft /> {workspace.sidebarVisible ? 'Hide sidebar' : 'Show sidebar'}
                </button>
              )}
              {stopDemo && <button type="button" onClick={() => { close(); stopDemo() }}><Square /> Stop demo</button>}
            </>
          )}
        />
      )}
    </nav>
  )
}
