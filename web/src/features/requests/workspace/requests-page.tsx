import type { RepoParams } from '@/api/types'
import type { RequestQueueItemResponse, RequestQueueSection } from '@/api/types.generated'
import { PageContent } from '@/components/page-header'
import { Button } from '@/components/ui/button'
import { useAuth } from '@clerk/tanstack-react-start'
import { Link, useLocation, useNavigate, useParams } from '@tanstack/react-router'
import { useCallback, useEffect, useEffectEvent, useMemo, useRef, useState, type ReactNode } from 'react'
import { useStableCallback } from '@/lib/use-stable-callback'
import { LockKeyhole, Search } from 'lucide-react'
import { isTypingTarget, overlayIsOpen } from '@/lib/keyboard-target'
import { RequestCreateDialog } from './request-create-dialog'
import {
  approveQueueRequestChecks,
  requestBacklogPageLoader,
  requestQueueLoaders,
} from '@/routes/-request-workspace-actions'
import { invalidateRepoResources } from '../../repo-detail/repo-resource'
import { resourceErrorMessage } from '@/lib/use-cached-resource'
import { RequestQueueCiApprovalDialog } from '../checks/request-ci-approval'
import { useRepositorySearch } from '../../repo-search/repository-search-context'
import { useRepoLayout, useRepoViews } from '../../repo-detail/repo-layout-context'
import { repoResourceScope } from '../../repo-detail/repo-resource-scope'
import { RepoViewingAsPicker, useViewingAs } from '../../repo-detail/use-viewing-as'
import { REQUEST_ASKS_SIDEBAR_QUERY, REQUEST_ASKS_SIDEBAR_PAGE_SIZE } from '../backlog/request-backlog-model'
import { loadMoreRequestBacklog, requestBacklogIdentity } from '../backlog/request-backlog-resource'
import { useRequestBacklog } from '../backlog/use-request-backlog'
import { PublicFeedbackDialog } from '../public-feedback-dialog'
import { RequestIndex } from './request-index'
import { RequestsPagePending } from './requests-page-pending'
import { useIdeaCapture } from './idea-capture'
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
import { useIdleRequestPageFiles } from './use-idle-request-page-files'
import { useRequestAttentionActions } from './use-request-attention-actions'
import { QUEUE_SEARCH_LIMIT, useRequestQueue, useSelectedQueueItem } from './use-request-queue'

export function RequestsPage({ children, params }: { children: ReactNode; params: RepoParams }) {
  const { userId, isLoaded } = useAuth()
  const { repo } = useRepoLayout()
  const publicCloneUrl = isLoaded && !userId && repo.access.actor === 'Public' && repo.lifecycle_state === 'Ready' ? repo.git_remote_url : null
  const scope = isLoaded ? repoResourceScope(repo, userId ?? null) : null
  return (
    <RequestsForViewer key={scope} params={params} publicCloneUrl={publicCloneUrl} scope={scope}>
      {children}
    </RequestsForViewer>
  )
}

function RequestsForViewer({ children, params, publicCloneUrl, scope }: {
  children: ReactNode
  params: RepoParams
  publicCloneUrl: string | null
  scope: string | null
}) {
  const { repo } = useRepoLayout()
  const { isSignedIn } = useAuth()
  const { anyone } = useRepoViews()
  const { view } = useViewingAs()
  const capture = useIdeaCapture(params, view, scope)
  return (
    <RequestWorkspaceContent
      key={view}
      ideaCapture={capture}
      feedbackAction={isSignedIn && repo.lifecycle_state === 'Ready' && repo.access.actor === 'Owner' && anyone && (
        <PublicFeedbackDialog key={anyone} publicView={anyone} repo={`${repo.owner_handle}/${repo.name}`} />
      )}
      identity={scope}
      maintainer={repo.access.actor !== 'Public'}
      params={params}
      publicCloneUrl={publicCloneUrl}
      version={String(repo.change_version)}
    >
      {children}
    </RequestWorkspaceContent>
  )
}

function RequestWorkspaceContent({
  children,
  feedbackAction,
  ideaCapture,
  identity: scope,
  maintainer,
  params,
  publicCloneUrl,
  version,
}: {
  children: ReactNode
  feedbackAction: ReactNode
  ideaCapture: ReactNode
  identity: string | null
  maintainer: boolean
  params: RepoParams
  publicCloneUrl: string | null
  version: string
}) {
  const selectedId = useParams({ strict: false, select: (value) => value.requestId })
  const { options, view } = useViewingAs()
  const { isSignedIn } = useAuth()
  const { repo } = useRepoLayout()
  const navigate = useNavigate()
  const changes = useLocation({ select: (location) => location.pathname.endsWith('/changes') })
  const input = useRef<HTMLInputElement>(null)
  const [sidebarVisible, setSidebarVisible] = useState(false)
  const [query, setQuery] = useState('')
  const [search, setSearch] = useState('')
  useEffect(() => {
    const timer = window.setTimeout(() => setSearch(query.trim()), 220)
    return () => window.clearTimeout(timer)
  }, [query])
  const repositorySearch = useRepositorySearch()
  const focusSearch = useEffectEvent(() => {
    if (!sidebarVisible) return repositorySearch.open('requests', '')
    if (selectedId && window.matchMedia('(max-width: 700px)').matches) {
      if (publicCloneUrl) return repositorySearch.open('requests', query)
      void navigate({ to: '/$owner/$repo/requests', params, search: (current) => ({ view: current.view }) })
        .then(() => input.current?.focus())
    } else {
      if (collapsed || focus) changeCollapsed(false)
      requestAnimationFrame(() => input.current?.focus())
    }
  })
  useEffect(() => {
    if (changes) return
    function search(event: KeyboardEvent) {
      if (event.ctrlKey || event.metaKey || event.altKey || event.defaultPrevented || event.isComposing || isTypingTarget(event.target) || overlayIsOpen()) return
      if (event.key === '[' && !sidebarVisible) {
        event.preventDefault()
        changeCollapsed(false)
        setSidebarVisible(true)
        return
      }
      if (event.key !== '/') return
      event.preventDefault()
      focusSearch()
    }
    document.addEventListener('keydown', search, true)
    return () => document.removeEventListener('keydown', search, true)
  }, [changes, sidebarVisible])
  const identity = scope && requestQueueIdentity(scope, view, search || null)
  const [collapsed, setCollapsed] = useState(readRequestWorkspaceCollapsed)
  const [focus, setFocus] = useState(false)
  const [customSnoozeItem, setCustomSnoozeItem] = useState<RequestQueueItemResponse | null>(null)
  const [approvingChecksItem, setApprovingChecksItem] = useState<RequestQueueItemResponse | null>(null)
  const [approvingChecksPending, setApprovingChecksPending] = useState(false)
  const [approvingChecksError, setApprovingChecksError] = useState<string | null>(null)
  useEffect(() => {
    document.documentElement.toggleAttribute('data-focus', focus)
    return () => document.documentElement.removeAttribute('data-focus')
  }, [focus])
  const toggleFocus = useCallback(() => setFocus((value) => !value), [])
  const load = useMemo(
    () => requestQueueLoaders({ owner: params.owner, repo: params.repo }, view, search || null),
    [params.owner, params.repo, view, search],
  )
  const baseLoad = useMemo(() => requestQueueLoaders({ owner: params.owner, repo: params.repo }, view, null),
    [params.owner, params.repo, view])
  const [queueReaders, setQueueReaders] = useState(0)
  const demandQueue = useCallback(() => {
    setQueueReaders((count) => count + 1)
    return () => setQueueReaders((count) => count - 1)
  }, [])
  const queueWanted = !selectedId || sidebarVisible || queueReaders > 0
  const base = useRequestQueue(scope, scope && requestQueueIdentity(scope, view), version, baseLoad, queueWanted)
  const filtered = useRequestQueue(scope, search ? identity : null, version, load, Boolean(search) && queueWanted)
  const queue = search ? filtered : base
  const asksQuery = useMemo(() => ({ ...REQUEST_ASKS_SIDEBAR_QUERY, search }), [search])
  const loadAsks = useMemo(
    () => requestBacklogPageLoader({ owner: params.owner, repo: params.repo }, view, asksQuery, REQUEST_ASKS_SIDEBAR_PAGE_SIZE),
    [params.owner, params.repo, view, asksQuery],
  )
  const [railOpened, setRailOpened] = useState(false)
  const openedRail = useCallback(() => setRailOpened(true), [])
  const asksEnabled = !selectedId || (sidebarVisible && !requestWorkspaceAsksDeferred({ collapsed, focus, railOpened, selectedId }))
  const asksIdentity = scope && requestBacklogIdentity(scope, view, asksQuery)
  const asks = useRequestBacklog(asksIdentity, version, loadAsks, asksEnabled)
  const [loadingMoreAsks, setLoadingMoreAsks] = useState(false)
  const loadMoreAsks = useCallback(() => {
    if (!asksIdentity) return
    setLoadingMoreAsks(true)
    void loadMoreRequestBacklog(asksIdentity, loadAsks).finally(() => setLoadingMoreAsks(false))
  }, [asksIdentity, loadAsks])
  const loadedPages = base.value?.pages
  const searchPages = filtered.value?.pages
  const { act, error, moves, pendingId } = useRequestAttentionActions(
    scope,
    identity,
    params,
    loadedPages,
    searchPages,
    selectedId,
  )
  const readerPages = useMemo(
    () => loadedPages && applyAttentionMoves(loadedPages, moves),
    [loadedPages, moves],
  )
  const pages = useMemo(
    () => search ? searchPages && applyAttentionMoves(searchPages, moves) : readerPages,
    [search, searchPages, moves, readerPages],
  )
  useIdleRequestPageFiles(Boolean(pages) && !queue.refreshing && !asks.refreshing)
  const { selected, childrenError } = useSelectedQueueItem(readerPages, selectedId, scope, params, view, version, maintainer && queueWanted, pages)

  const onAction = useStableCallback((item: RequestQueueItemResponse, command: RequestAttentionCommand) => {
    void act(item, command)
  })
  const onApproveChecks = useStableCallback((item: RequestQueueItemResponse) => {
    setApprovingChecksError(null)
    setApprovingChecksItem(item)
  })
  async function confirmQueueChecksApproval(item: RequestQueueItemResponse, headOid: string) {
    setApprovingChecksPending(true)
    setApprovingChecksError(null)
    try {
      await approveQueueRequestChecks({
        data: { ...params, request_id: item.request.id, expected_head_oid: headOid },
      })
      if (scope) {
        invalidateRepoResources(scope, [{ topic: 'requestList' }, { topic: 'request', requestId: item.request.id }])
      }
      return true
    } catch (cause) {
      setApprovingChecksError(resourceErrorMessage(cause, 'CI could not be started.'))
      return false
    } finally {
      setApprovingChecksPending(false)
    }
  }
  const toggleSidebar = useStableCallback(() => {
    setSidebarVisible(!sidebarVisible)
    setFocus(false)
    setQuery('')
    setSearch('')
    if (!sidebarVisible) changeCollapsed(false)
  })
  const actOnSelected = useStableCallback((command: RequestAttentionCommand) => {
    if (selected) onAction(selected, command)
  })
  const pending = pendingId !== null
  const workspace = useMemo(
    () => ({ act: actOnSelected, childrenError, demandQueue, pending, sidebarVisible, toggleSidebar }),
    [actOnSelected, childrenError, demandQueue, pending, sidebarVisible, toggleSidebar],
  )
  const workspaceQueue = useMemo(() => ({ pages: readerPages, selected }), [readerPages, selected])
  const snooze = customSnoozeItem && (
    <RequestCustomSnoozeDialog
      onClose={() => setCustomSnoozeItem(null)}
      onSnooze={(until_unix) => void act(customSnoozeItem, { action: 'snooze', until_unix })}
    />
  )
  const approvingHeadOid = approvingChecksItem?.request.change?.head_oid
  const approveChecksDialog = approvingChecksItem?.check_triage && approvingHeadOid ? (
    <RequestQueueCiApprovalDialog
      author={approvingChecksItem.author}
      authorRecord={approvingChecksItem.author_record}
      diffStat={approvingChecksItem.request.diff_stat}
      error={approvingChecksError}
      headOid={approvingHeadOid}
      onClose={() => {
        setApprovingChecksItem(null)
        setApprovingChecksError(null)
      }}
      onConfirm={() => confirmQueueChecksApproval(approvingChecksItem, approvingHeadOid)}
      pending={approvingChecksPending}
      title={approvingChecksItem.request.title}
      triage={approvingChecksItem.check_triage}
    />
  ) : null

  function changeCollapsed(value: boolean) {
    setCollapsed(value)
    saveRequestWorkspaceCollapsed(value)
    if (!value) setFocus(false)
  }

  function loadMore(section: RequestQueueSection) {
    if (identity) void loadMoreRequestQueue(identity, section, load)
  }

  function retryQueue() {
    if (base.error) base.retry()
    if (filtered.error) filtered.retry()
  }

  const canCreate = scope && isSignedIn && repo.lifecycle_state === 'Ready'
  const fullView = useRepoViews().full
  const visibility = canCreate && maintainer && repo.vcs_backend === 'native' && view === fullView ? (
    <Button asChild size="sm" variant="ghost">
      <Link params={params} to="/$owner/$repo/settings" search={{ section: 'visibility' }} title="Visibility requests">
        <LockKeyhole aria-hidden />
        <span className={sidebarVisible ? 'sr-only' : undefined}>Visibility requests</span>
      </Link>
    </Button>
  ) : null
  const picker = options.length > 1 && <RepoViewingAsPicker compact />
  if (!sidebarVisible && !selectedId) {
    const failure = (queue.error ?? asks.error) && (
      <div className="text-sm" role="alert">
        Could not load requests.{' '}
        <Button onClick={() => { retryQueue(); if (asks.error) asks.retry() }} size="sm" variant="secondary">Try again</Button>
      </div>
    )
    if (!pages || !asks.value) return failure ? <PageContent>{failure}</PageContent> : <RequestsPagePending />
    return (
      <RequestIndex
        onShowSidebar={toggleSidebar}
        capture={<>
          {canCreate && ideaCapture}
          {failure}
        </>}
        tools={<>
          {visibility}
          {picker}
          {canCreate && !maintainer && <RequestCreateDialog kind="draft" params={params} scope={scope} view={view} />}
        </>}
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
      sidebar={sidebarVisible && (
        <RequestWorkspaceSidebar
          onHide={toggleSidebar}
          search={(
            <label className="request-workspace-search">
              <Search aria-hidden className="size-3.5 shrink-0" />
              <input
                aria-label="Search requests"
                className="min-w-0 flex-1 bg-transparent text-foreground outline-none placeholder:text-muted-foreground"
                onChange={(event) => setQuery(event.target.value)}
                maxLength={QUEUE_SEARCH_LIMIT}
                placeholder="Filter"
                ref={input}
                type="search"
                value={query}
              />
              {!changes && !query && <kbd className="request-workspace-search-key">/</kbd>}
            </label>
          )}
          searching={Boolean(search)}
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
          error={queue.error ?? base.error}
          loading={queue.refreshing}
          skeleton={!queue.value}
          maintainer={maintainer}
          onAction={onAction}
          onApproveChecks={onApproveChecks}
          onCustomSnooze={setCustomSnoozeItem}
          onCollapsedChange={changeCollapsed}
          onFocusToggle={toggleFocus}
          onRailOpen={openedRail}
          onLoadMore={loadMore}
          onRetry={retryQueue}
          pages={pages}
          params={params}
          pendingId={pendingId}
          selectedId={selectedId}
          create={canCreate ? (
            <RequestCreateDialog compact kind={maintainer ? 'ask' : 'draft'} params={params} scope={scope} view={view} />
          ) : null}
          footer={feedbackAction || visibility || options.length > 1 ? (
            <>
              {picker}
              {visibility}
              {feedbackAction}
            </>
          ) : null}
        />
      )}
    >
      <RequestWorkspaceProvider queue={workspaceQueue} value={workspace}>{children}</RequestWorkspaceProvider>
      {snooze}
      {approveChecksDialog}
    </RequestWorkspaceShell>
  )
}
