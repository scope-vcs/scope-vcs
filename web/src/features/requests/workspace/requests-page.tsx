import type { RepoParams } from '@/api/types'
import type { RequestQueueItemResponse } from '@/api/types.generated'
import { useAuth } from '@clerk/tanstack-react-start'
import { useParams } from '@tanstack/react-router'
import { useCallback, useEffect, useMemo, useState, type ReactNode } from 'react'
import { requestAsksSidebarLoader, requestQueuePageLoader } from '@/routes/-request-workspace-actions'
import { useRepoLayout } from '../../repo-detail/repo-layout-context'
import { repoResourceScope } from '../../repo-detail/repo-resource-scope'
import { RepoViewingAsPicker, useViewingAs } from '../../repo-detail/use-viewing-as'
import { REQUEST_ASKS_SIDEBAR_QUERY } from '../backlog/request-backlog-model'
import { loadMoreRequestBacklog, requestBacklogIdentity } from '../backlog/request-backlog-resource'
import { useRequestBacklog } from '../backlog/use-request-backlog'
import { REQUEST_QUEUE_SECTION_ORDER } from './request-list-model'
import {
  loadMoreRequestQueue,
  requestQueueIdentity,
} from './request-queue-cache'
import { RequestWorkspaceSidebar } from './request-workspace-sidebar'
import { requestAskTabMetadata, requestTabMetadata } from './request-tab-model'
import { useRequestTabStore, useRequestTabs } from './request-tab-store'
import { RequestTabStrip } from './request-tab-strip'
import { RequestWorkspaceShell } from './request-workspace-shell'
import { RequestWorkspaceProvider } from './request-workspace-context'
import {
  readRequestWorkspaceCollapsed,
  saveRequestWorkspaceCollapsed,
} from './request-workspace-collapse'
import { applyAttentionMoves } from './request-attention-moves'
import { RequestCustomSnoozeDialog } from './request-custom-snooze-dialog'
import { useRequestAttentionActions } from './use-request-attention-actions'
import { useRequestQueue } from './use-request-queue'

export function RequestsPage({ children, params }: { children: ReactNode; params: RepoParams }) {
  const { userId, isLoaded } = useAuth()
  const { repo } = useRepoLayout()
  const scope = isLoaded ? repoResourceScope(repo, userId ?? null) : null
  return (
    <RequestWorkspaceContent
      key={scope ?? 'pending'}
      identity={scope}
      maintainer={repo.access.actor !== 'Public'}
      params={params}
      version={String(repo.change_version)}
    >
      {children}
    </RequestWorkspaceContent>
  )
}

function RequestWorkspaceContent({
  children,
  identity: scope,
  maintainer,
  params,
  version,
}: {
  children: ReactNode
  identity: string | null
  maintainer: boolean
  params: RepoParams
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
    () => requestQueuePageLoader({ owner: params.owner, repo: params.repo }, view),
    [params.owner, params.repo, view],
  )
  const queue = useRequestQueue(identity, version, load)
  const loadAsks = useMemo(
    () => requestAsksSidebarLoader({ owner: params.owner, repo: params.repo }, view),
    [params.owner, params.repo, view],
  )
  const asksIdentity = scope && requestBacklogIdentity(scope, view, REQUEST_ASKS_SIDEBAR_QUERY)
  const asks = useRequestBacklog(asksIdentity, version, loadAsks)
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
  const queued = useMemo(
    () => REQUEST_QUEUE_SECTION_ORDER.flatMap((section) => pages?.[section].requests ?? []),
    [pages],
  )
  const selected = queued.find((item) => item.request.id === selectedId) ?? null
  const tabStore = useRequestTabStore(scope)
  const { tabs } = useRequestTabs(scope)
  const openTabIds = useMemo(() => new Set(tabs.map((tab) => tab.id)), [tabs])
  const askItems = asks.value?.requests
  const metadata = useMemo(
    () => [
      ...queued.map(({ request }) => requestTabMetadata(request)),
      ...(askItems ?? []).map(requestAskTabMetadata),
    ],
    [askItems, queued],
  )
  useEffect(() => {
    if (!tabStore || metadata.length === 0) return
    tabStore.refresh(metadata)
  }, [metadata, tabStore])
  useEffect(() => {
    if (!tabStore || metadata.length === 0 || !tabs.some((tab) => tab.title === '')) return
    tabStore.refresh(metadata, { fillMissingOnly: true })
  }, [metadata, tabStore, tabs])

  function changeCollapsed(value: boolean) {
    setCollapsed(value)
    saveRequestWorkspaceCollapsed(value)
    if (!value) setFocus(false)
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
          asksPending={asks.status === 'loading'}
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
          onAction={(item, command) => void act(item, command)}
          onCustomSnooze={setCustomSnoozeItem}
          onCollapsedChange={changeCollapsed}
          onFocusToggle={toggleFocus}
          onLoadMore={(section) => {
            if (identity) void loadMoreRequestQueue(identity, section, load)
          }}
          onPin={(requestId) => tabStore?.pin(requestId)}
          onRetry={queue.retry}
          openTabIds={openTabIds}
          pages={pages}
          params={params}
          pendingId={pendingId}
          selectedId={selectedId}
          viewingAs={options.length > 1 ? <RepoViewingAsPicker compact /> : null}
        />
      }
      tabStrip={<RequestTabStrip params={params} scope={scope} />}
    >
      <RequestWorkspaceProvider
        value={{
          selected,
          claim: () => {
            if (selected) void act(selected, { action: 'claim' })
          },
          release: () => {
            if (selected) void act(selected, { action: 'release' })
          },
        }}
      >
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
