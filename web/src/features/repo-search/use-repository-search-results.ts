import type { RepoParams } from '@/api/types'
import type { RepoSummaryResponse, ViewId } from '@/api/types.generated'
import { useCachedResource } from '@/lib/use-cached-resource'
import { loadHistoryPage } from '@/routes/-repo-history-actions'
import { requestBacklogPageLoader, requestQueueLoaders } from '@/routes/-request-workspace-actions'
import { useCallback, useMemo } from 'react'
import { appendHistoryPage } from '../history/history-pagination'
import { historyFeedResource } from '../history/history-resource-cache'
import { repoResourceKey } from '../repo-detail/repo-resource'
import { loadMoreRequestBacklog, requestBacklogIdentity } from '../requests/backlog/request-backlog-resource'
import { useRequestBacklog } from '../requests/backlog/use-request-backlog'
import { REQUEST_QUEUE_SECTION_ORDER } from '../requests/workspace/request-list-model'
import { loadMoreRequestQueue, requestQueueIdentity } from '../requests/workspace/request-queue-cache'
import { useRequestQueue } from '../requests/workspace/use-request-queue'
import { repositorySearchFeed, type RepositorySearchFilter, type RepositorySearchResults } from './repository-search-model'

export function useRepositorySearchResults({
  filter,
  params: { owner, repo: repoName },
  query,
  repo,
  scope,
  view,
}: {
  filter: RepositorySearchFilter
  params: RepoParams
  query: string
  repo: RepoSummaryResponse
  scope: string | null
  view: ViewId
}) {
  const feed = repositorySearchFeed(filter)
  const includesAsks = filter === 'all' && query !== ''
  const search = query === '' ? null : query
  const sections = useMemo(
    () => REQUEST_QUEUE_SECTION_ORDER.filter((section) => search !== null || filter === 'versions' || section !== 'done'),
    [filter, search],
  )
  const queueIdentity = scope && (filter === 'all' || filter === 'requests' || filter === 'versions')
    ? requestQueueIdentity(scope, view, search)
    : null
  const queueLoaders = useMemo(
    () => requestQueueLoaders({ owner, repo: repoName }, view, search),
    [owner, repoName, search, view],
  )
  const queue = useRequestQueue(scope, queueIdentity, String(repo.change_version), queueLoaders)

  const historyIdentity = scope && filter !== 'requests' ? repoResourceKey(scope, view, feed, ...search ? [search] : []) : null
  const loadHistory = useCallback(
    (before: string | null, signal?: AbortSignal) => loadHistoryPage({
      data: { before, feed, owner, repo: repoName, search, view },
      signal,
    }),
    [feed, owner, repoName, search, view],
  )
  const history = useCachedResource({
    fallbackError: 'History is unavailable.',
    identity: historyIdentity,
    load: useCallback(
      (signal: AbortSignal) => loadHistory(null, signal)
        .then(({ entries, next_cursor }) => ({ entries, next_cursor })),
      [loadHistory],
    ),
    resource: historyFeedResource,
    version: String(repo.content_version),
  })

  const asksQuery = useMemo(() => ({ search: search ?? '', working: 'anyone' as const, sort: 'newest' as const }), [search])
  const asksIdentity = scope && includesAsks ? requestBacklogIdentity(scope, view, asksQuery) : null
  const loadAsks = useMemo(
    () => requestBacklogPageLoader({ owner, repo: repoName }, view, asksQuery),
    [asksQuery, owner, repoName, view],
  )
  const asks = useRequestBacklog(asksIdentity, String(repo.change_version), loadAsks)

  const pages = queue.value?.pages
  const asksPage = includesAsks ? asks.value : null
  const results = useMemo<RepositorySearchResults>(() => ({
    asks: asksPage?.requests ?? [],
    history: history.value?.entries ?? [],
    requests: sections.flatMap((section) => pages?.[section].requests ?? []),
  }), [asksPage, history.value, pages, sections])
  const pagedSections = sections.filter((section) => pages?.[section].next_cursor)

  async function loadMoreRequests() {
    if (!queueIdentity) return
    for (const section of pagedSections) await loadMoreRequestQueue(queueIdentity, section, queueLoaders)
  }

  async function loadMoreAsks() {
    if (asksIdentity && asksPage?.next_cursor) await loadMoreRequestBacklog(asksIdentity, loadAsks)
  }

  async function loadOlderHistory() {
    if (!historyIdentity) return
    const snapshot = historyFeedResource.getSnapshot(historyIdentity)
    const before = snapshot.value?.next_cursor
    if (!snapshot.value || !before) return
    const page = await loadHistory(before)
    historyFeedResource.writeIfUnchanged(
      historyIdentity,
      snapshot,
      appendHistoryPage(snapshot.value, page, before),
      snapshot.version ?? '',
    )
  }

  return {
    failure: queue.error ? queue : history.error ? history : asksIdentity && asks.error ? asks : null,
    hasMore: Boolean(asksPage?.next_cursor ?? history.value?.next_cursor ?? pagedSections.length),
    loadMore: () => Promise.all([loadMoreRequests(), loadMoreAsks(), loadOlderHistory()]),
    loaded: (!queueIdentity || queue.status === 'loaded') && (!historyIdentity || history.status === 'loaded') && (!asksIdentity || asks.status === 'loaded'),
    results,
  }
}
