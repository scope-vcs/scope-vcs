import type { RepoParams } from '@/api/types'
import type { RequestQueueItemResponse, RequestQueueSection } from '@/api/types.generated'
import { PendingSurface } from '@/components/pending-surface'
import { Button } from '@/components/ui/button'
import { useAuth } from '@clerk/tanstack-react-start'
import { useParams } from '@tanstack/react-router'
import { useCallback, useEffect, useMemo, useState, type ReactNode } from 'react'
import { useStableCallback } from '@/lib/use-stable-callback'
import { requestAsksSidebarLoader, requestQueueLoaders } from '@/routes/-request-workspace-actions'
import { useRepoLayout, useRepoViews } from '../../repo-detail/repo-layout-context'
import { repoResourceScope } from '../../repo-detail/repo-resource-scope'
import { RepoViewingAsPicker, useViewingAs } from '../../repo-detail/use-viewing-as'
import { REQUEST_ASKS_SIDEBAR_QUERY } from '../backlog/request-backlog-model'
import { loadMoreRequestBacklog, requestBacklogIdentity } from '../backlog/request-backlog-resource'
import { useRequestBacklog } from '../backlog/use-request-backlog'
import { PublicFeedbackDialog } from '../public-feedback-dialog'
import { PublicRequests } from '../public-requests'
import { REQUEST_QUEUE_SECTION_ORDER } from './request-list-model'
import {
  loadMoreRequestQueue,
  requestQueueIdentity,
} from './request-queue-cache'
import { requestWorkspaceAsksDeferred } from './request-workspace-model'
import { RequestWorkspaceSidebar } from './request-workspace-sidebar'
import { RequestWorkspaceShell } from './request-workspace-shell'
import { RequestWorkspaceProvider } from './request-workspace-context'
import {
  readRequestWorkspaceCollapsed,
  saveRequestWorkspaceCollapsed,
} from './request-workspace-collapse'
import { applyAttentionMoves } from './request-attention-moves'
import type { RequestAttentionCommand } from './request-attention-api'
import { RequestCustomSnoozeDialog } from './request-custom-snooze-dialog'
import { useRequestAttentionActions } from './use-request-attention-actions'
import { useRequestQueue } from './use-request-queue'

export function RequestsPage({ children, params }: { children: ReactNode; params: RepoParams }) {
  const { userId, isLoaded, isSignedIn } = useAuth()
  const { repo } = useRepoLayout()
  const { anyone } = useRepoViews()
  const scope = isLoaded ? repoResourceScope(repo, userId ?? null) : null
  return (
    <RequestWorkspaceContent
      key={scope ?? 'pending'}
      feedbackAction={isSignedIn && repo.lifecycle_state === 'Ready' && repo.access.actor === 'Owner' && anyone && (
        <PublicFeedbackDialog key={anyone} publicView={anyone} repo={`${repo.owner_handle}/${repo.name}`} />
      )}
      identity={scope}
      maintainer={repo.access.actor !== 'Public'}
      params={params}
      publicCloneUrl={isLoaded && !userId && repo.access.actor === 'Public' && repo.lifecycle_state === 'Ready' ? repo.git_remote_url : null}
      version={String(repo.change_version)}
    >
      {children}
    </RequestWorkspaceContent>
  )
}

function RequestWorkspaceContent({
  children,
  feedbackAction,
  identity: scope,
  maintainer,
  params,
  publicCloneUrl,
  version,
}: {
  children: ReactNode
  feedbackAction: ReactNode
  identity: string | null
  maintainer: boolean
  params: RepoParams
  publicCloneUrl: string | null
  version: string
}) {
  const selectedId = useParams({ strict: false, select: (value) => value.requestId })
  const { options, view } = useViewingAs()
  const identity = scope && requestQueueIdentity(scope, view)
  const [collapsed, setCollapsed] = useState(readRequestWorkspaceCollapsed)
  const [focus, setFocus] = useState(false)
  const [customSnoozeItem, setCustomSnoozeItem] = useState<RequestQueueItemResponse | null>(null)
  useEffect(() => {
    document.documentElement.toggleAttribute('data-focus', focus)
    return () => document.documentElement.removeAttribute('data-focus')
  }, [focus])
  const toggleFocus = useCallback(() => setFocus((value) => !value), [])
  const load = useMemo(
    () => requestQueueLoaders({ owner: params.owner, repo: params.repo }, view),
    [params.owner, params.repo, view],
  )
  const queue = useRequestQueue(scope, identity, version, load)
  const loadAsks = useMemo(
    () => requestAsksSidebarLoader({ owner: params.owner, repo: params.repo }, view),
    [params.owner, params.repo, view],
  )
  const [railOpened, setRailOpened] = useState(false)
  const openedRail = useCallback(() => setRailOpened(true), [])
  const asksEnabled = !requestWorkspaceAsksDeferred({ collapsed, focus, railOpened, selectedId })
  const asksIdentity = scope && requestBacklogIdentity(scope, view, REQUEST_ASKS_SIDEBAR_QUERY)
  const asks = useRequestBacklog(asksIdentity, version, loadAsks, asksEnabled)
  const [loadingMoreAsks, setLoadingMoreAsks] = useState(false)
  const loadMoreAsks = useCallback(() => {
    if (!asksIdentity) return
    setLoadingMoreAsks(true)
    void loadMoreRequestBacklog(asksIdentity, loadAsks).finally(() => setLoadingMoreAsks(false))
  }, [asksIdentity, loadAsks])
  const loadedPages = queue.value?.pages
  const { act, error, moves, pendingId } = useRequestAttentionActions(
    identity,
    params,
    loadedPages,
    selectedId,
  )
  const pages = useMemo(
    () => loadedPages && applyAttentionMoves(loadedPages, moves),
    [loadedPages, moves],
  )
  const selected =
    REQUEST_QUEUE_SECTION_ORDER.flatMap((section) => pages?.[section].requests ?? []).find(
      (item) => item.request.id === selectedId,
    ) ?? null

  const onAction = useStableCallback((item: RequestQueueItemResponse, command: RequestAttentionCommand) => {
    void act(item, command)
  })
  const claim = useCallback(() => {
    if (selected) onAction(selected, { action: 'claim' })
  }, [onAction, selected])
  const release = useCallback(() => {
    if (selected) onAction(selected, { action: 'release' })
  }, [onAction, selected])
  const workspace = useMemo(() => ({ selected, claim, release }), [claim, release, selected])

  function changeCollapsed(value: boolean) {
    setCollapsed(value)
    saveRequestWorkspaceCollapsed(value)
    if (!value) setFocus(false)
  }

  function loadMore(section: RequestQueueSection) {
    if (identity) void loadMoreRequestQueue(identity, section, load)
  }

  if (publicCloneUrl && !selectedId) {
    if (queue.error || asks.error) {
      return (
        <div className="p-6 text-sm" role="alert">
          Could not load requests.{' '}
          <Button onClick={queue.error ? queue.retry : asks.retry} size="sm" variant="secondary">Try again</Button>
        </div>
      )
    }
    if (!pages || !asks.value) return <PendingSurface label="Loading requests" />
    return (
      <PublicRequests
        asks={asks.value}
        cloneUrl={publicCloneUrl}
        loading={queue.refreshing}
        loadingAsks={loadingMoreAsks}
        onLoadMore={loadMore}
        onLoadMoreAsks={loadMoreAsks}
        pages={pages}
        params={params}
      />
    )
  }

  return (
    <RequestWorkspaceShell
      collapsed={collapsed || focus}
      detailOpenOnMobile={Boolean(selectedId)}
      focus={focus}
      onCollapsedChange={changeCollapsed}
      sidebar={
        <RequestWorkspaceSidebar
          actionError={error}
          asksPending={asksEnabled && asks.status === 'loading'}
          asks={asks.value || asks.error ? {
            error: Boolean(asks.error),
            loadingMore: loadingMoreAsks,
            onLoadMore: loadMoreAsks,
            onRetry: asks.retry,
            page: asks.value,
          } : undefined}
          collapsed={collapsed || focus}
          focus={focus}
          error={queue.error ? 'Could not load requests. Try again.' : null}
          loading={queue.refreshing}
          skeleton={!queue.value}
          maintainer={maintainer}
          onAction={onAction}
          onCustomSnooze={setCustomSnoozeItem}
          onCollapsedChange={changeCollapsed}
          onFocusToggle={toggleFocus}
          onRailOpen={openedRail}
          onLoadMore={loadMore}
          onRetry={queue.retry}
          pages={pages}
          params={params}
          pendingId={pendingId}
          selectedId={selectedId}
          footer={feedbackAction || options.length > 1 ? (
            <>
              {options.length > 1 && <RepoViewingAsPicker compact />}
              {feedbackAction}
            </>
          ) : null}
        />
      }
    >
      <RequestWorkspaceProvider value={workspace}>
        {children}
      </RequestWorkspaceProvider>
      {customSnoozeItem && (
        <RequestCustomSnoozeDialog
          onClose={() => setCustomSnoozeItem(null)}
          onSnooze={(until_unix) => void act(customSnoozeItem, { action: 'snooze', until_unix })}
        />
      )}
    </RequestWorkspaceShell>
  )
}
