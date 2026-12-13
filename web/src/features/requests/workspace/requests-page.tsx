import { PageRail } from '@/components/page-header'
import type { RepoParams } from '@/api/types'
import type { RequestQueueItemResponse, RequestQueueSection } from '@/api/types.generated'
import { PendingSurface } from '@/components/pending-surface'
import { Button } from '@/components/ui/button'
import { useAuth } from '@clerk/tanstack-react-start'
import { useLocation, useNavigate, useParams } from '@tanstack/react-router'
import { useCallback, useEffect, useEffectEvent, useMemo, useRef, useState, type ReactNode } from 'react'
import { useStableCallback } from '@/lib/use-stable-callback'
import { Search } from 'lucide-react'
import { isTypingTarget, overlayIsOpen } from '@/lib/keyboard-target'
import { REPOSITORY_SEARCH_INPUT_ID } from '../../repo-search/repository-search-context'
import { RequestCreateDialog } from './request-create-dialog'
import { groupReviews } from './request-review-model'
import { RequestReviewQueue } from './request-review-queue'
import './request-review.css'
import { requestBacklogPageLoader, requestQueueLoaders } from '@/routes/-request-workspace-actions'
import { useRepoLayout, useRepoViews } from '../../repo-detail/repo-layout-context'
import { repoResourceScope } from '../../repo-detail/repo-resource-scope'
import { RepoViewingAsPicker, useViewingAs } from '../../repo-detail/use-viewing-as'
import { REQUEST_ASKS_SIDEBAR_QUERY, REQUEST_ASKS_SIDEBAR_PAGE_SIZE } from '../backlog/request-backlog-model'
import { loadMoreRequestBacklog, requestBacklogIdentity } from '../backlog/request-backlog-resource'
import { useRequestBacklog } from '../backlog/use-request-backlog'
import { PublicFeedbackDialog } from '../public-feedback-dialog'
import { PublicRequests } from '../public-requests'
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
import { QUEUE_SEARCH_LIMIT, useRequestQueue, useSelectedQueueItem } from './use-request-queue'

export function RequestsPage({ children, params }: { children: ReactNode; params: RepoParams }) {
  const { userId, isLoaded, isSignedIn } = useAuth()
  const { repo } = useRepoLayout()
  const { anyone } = useRepoViews()
  const { view } = useViewingAs()
  const scope = isLoaded ? repoResourceScope(repo, userId ?? null) : null
  return (
    <RequestWorkspaceContent
      key={JSON.stringify([scope, view])}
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
  const { isSignedIn } = useAuth()
  const { repo } = useRepoLayout()
  const changes = useLocation({ select: (location) => location.pathname.endsWith('/changes') })
  const navigate = useNavigate()
  const input = useRef<HTMLInputElement>(null)
  const [query, setQuery] = useState('')
  const [term, setTerm] = useState('')
  useEffect(() => {
    const timer = window.setTimeout(() => setTerm(query.trim()), 220)
    return () => window.clearTimeout(timer)
  }, [query])
  const focusSearch = useEffectEvent(() => {
    if (selectedId && window.matchMedia('(max-width: 780px)').matches) {
      void navigate({ to: '/$owner/$repo/requests', params, search: (current) => ({ view: current.view }) })
        .then(() => input.current?.focus())
    } else {
      if (collapsed) changeCollapsed(false)
      requestAnimationFrame(() => input.current?.focus())
    }
  })
  useEffect(() => {
    function search(event: KeyboardEvent) {
      if (event.key !== '/' || event.ctrlKey || event.metaKey || event.altKey || event.defaultPrevented || !input.current || isTypingTarget(event.target) || overlayIsOpen()) return
      event.preventDefault()
      focusSearch()
    }
    document.addEventListener('keydown', search, true)
    return () => document.removeEventListener('keydown', search, true)
  }, [])
  const search = changes ? '' : term
  const identity = scope && requestQueueIdentity(scope, view, search || null)
  const [collapsed, setCollapsed] = useState(readRequestWorkspaceCollapsed)
  const [focus, setFocus] = useState(false)
  const [customSnoozeItem, setCustomSnoozeItem] = useState<RequestQueueItemResponse | null>(null)
  useEffect(() => {
    document.documentElement.toggleAttribute('data-focus', changes && focus)
    return () => document.documentElement.removeAttribute('data-focus')
  }, [changes, focus])
  const toggleFocus = useCallback(() => setFocus((value) => !value), [])
  const load = useMemo(
    () => requestQueueLoaders({ owner: params.owner, repo: params.repo }, view, search || null),
    [params.owner, params.repo, view, search],
  )
  const baseLoad = useMemo(() => requestQueueLoaders({ owner: params.owner, repo: params.repo }, view, null),
    [params.owner, params.repo, view])
  const base = useRequestQueue(scope, scope && requestQueueIdentity(scope, view), version, baseLoad)
  const filtered = useRequestQueue(scope, search ? identity : null, version, load, Boolean(search))
  const queue = search ? filtered : base
  const asksQuery = useMemo(() => ({ ...REQUEST_ASKS_SIDEBAR_QUERY, search }), [search])
  const loadAsks = useMemo(
    () => requestBacklogPageLoader({ owner: params.owner, repo: params.repo }, view, asksQuery, REQUEST_ASKS_SIDEBAR_PAGE_SIZE),
    [params.owner, params.repo, view, asksQuery],
  )
  const [railOpened, setRailOpened] = useState(false)
  const openedRail = useCallback(() => setRailOpened(true), [])
  const asksEnabled = !changes || !requestWorkspaceAsksDeferred({ collapsed, focus, railOpened, selectedId })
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
  const initialSelection = useRef(!selectedId)
  useEffect(() => {
    if (!initialSelection.current || !scope) return
    if (selectedId || query || changes || window.matchMedia('(max-width: 780px)').matches || !isSignedIn || document.activeElement?.id === REPOSITORY_SEARCH_INPUT_ID) {
      initialSelection.current = false
      return
    }
    if (!pages) return
    initialSelection.current = false
    const groups = groupReviews(pages, [], maintainer)
    const first = maintainer
      ? groups.get('needs_you') ?? groups.get('unclaimed')
      : groups.get('drafts') ?? groups.get('mine')
    const requestId = first?.[0]?.request.id
    if (requestId) void navigate({
      to: '/$owner/$repo/requests/$requestId',
      params: { ...params, requestId },
      search: (current) => ({ view: current.view }),
      replace: true,
      resetScroll: false,
    })
  }, [changes, isSignedIn, maintainer, navigate, pages, params, query, scope, selectedId])

  const { selected, childrenError } = useSelectedQueueItem(readerPages, selectedId, scope, params, view, version, maintainer, pages)

  const onAction = useStableCallback((item: RequestQueueItemResponse, command: RequestAttentionCommand) => {
    void act(item, command)
  })
  const workspace = {
    pages: readerPages,
    childrenError,
    selected,
    pending: pendingId !== null,
    act: (command: RequestAttentionCommand) => { if (selected) onAction(selected, command) },
    customSnooze: () => setCustomSnoozeItem(selected),
  }
  const snooze = customSnoozeItem && (
    <RequestCustomSnoozeDialog
      onClose={() => setCustomSnoozeItem(null)}
      onSnooze={(until_unix) => void act(customSnoozeItem, { action: 'snooze', until_unix })}
    />
  )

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

  if (!changes) return (
    <PageRail as="section" className="request-review">
      {(search ? [base, filtered, asks] : [base, asks]).map((resource) => resource.error && (
        <p className="py-2 text-sm text-danger-strong" key={resource.identity} role="alert">
          {resource.error} <Button onClick={resource.retry} size="sm" variant="secondary">Try again</Button>
        </p>
      ))}
      <RequestWorkspaceProvider value={workspace}>
        <RequestReviewQueue
          acknowledge={(item) => onAction(item, { action: 'acknowledge' })}
          asks={asks.value}
          collapsed={collapsed}
          onCollapsedChange={changeCollapsed}
          footer={!pages && !queue.error ? <PendingSurface label="Loading requests" /> : feedbackAction}
          searching={Boolean(search)}
          loading={queue.refreshing || asks.refreshing || loadingMoreAsks}
          loadMore={(source) => source === 'asks' ? loadMoreAsks() : loadMore(source)}
          maintainer={maintainer}
          pages={pages}
          params={params}
          selectedId={selectedId}
          tools={(
            <>
              <h1 className="mr-auto text-lg font-semibold tracking-tight">Requests</h1>
              {scope && isSignedIn && repo.lifecycle_state === 'Ready' && (
                <RequestCreateDialog kind={maintainer ? 'ask' : 'draft'} params={params} scope={scope} view={view} />
              )}
              <div className="flex w-full items-center gap-2">
                <label className="review-search">
                  <Search aria-hidden className="size-4 shrink-0" />
                  <input
                    aria-label="Search requests"
                    className="min-w-0 flex-1 text-foreground outline-none"
                    onChange={(event) => setQuery(event.target.value)}
                    maxLength={QUEUE_SEARCH_LIMIT}
                    placeholder="Search"
                    ref={input}
                    type="search"
                    value={query}
                  />
                  {!query && <kbd>/</kbd>}
                </label>
                {options.length > 1 && <RepoViewingAsPicker />}
              </div>
            </>
          )}
        >
          {error && <p className="text-sm text-danger-strong" role="alert">{error}</p>}
          {children}
        </RequestReviewQueue>
      </RequestWorkspaceProvider>
      {snooze}
    </PageRail>
  )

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
      {children}
      {snooze}
    </RequestWorkspaceShell>
  )
}
