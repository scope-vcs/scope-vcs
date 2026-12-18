import type { RepoParams } from '@/api/types'
import type { HistoryFeed, RepoSummaryResponse, ViewId } from '@/api/types.generated'
import { useRepoLayout } from '@/features/repo-detail/repo-layout-context'
import { repoResourceKey } from '../repo-detail/repo-resource'
import { repoResourceScope } from '@/features/repo-detail/repo-resource-scope'
import { useCachedResource } from '@/lib/use-cached-resource'
import { loadHistoryPage } from '@/routes/-repo-history-actions'
import { useAuth } from '@clerk/tanstack-react-start'
import { useCallback } from 'react'
import { historyFeedResource } from './history-resource-cache'

function loadFirstHistoryPage({ owner, repo }: RepoParams, view: ViewId, feed: HistoryFeed, signal: AbortSignal) {
  return loadHistoryPage({ data: { view, before: null, feed, owner, repo }, signal })
    .then(({ entries, next_cursor }) => ({ entries, next_cursor }))
}

export function preloadHistoryFeed(params: RepoParams, repo: RepoSummaryResponse, scope: string, view: ViewId, feed: HistoryFeed) {
  return historyFeedResource.ensure(
    repoResourceKey(scope, view, feed),
    String(repo.content_version),
    (signal) => loadFirstHistoryPage(params, view, feed, signal),
  )
}

export function useHistoryFeed({
  view,
  enabled = true,
  feed,
  params,
}: {
  view: ViewId
  enabled?: boolean
  feed: HistoryFeed
  params: RepoParams
}) {
  const { isLoaded, userId } = useAuth()
  const { repo } = useRepoLayout()
  const identity = isLoaded
    ? repoResourceKey(repoResourceScope(repo, userId ?? null), view, feed)
    : null
  const version = String(repo.content_version)
  const { owner, repo: repoName } = params
  const load = useCallback(
    (signal: AbortSignal) => loadFirstHistoryPage({ owner, repo: repoName }, view, feed, signal),
    [view, feed, owner, repoName],
  )
  const resource = useCachedResource({
    enabled,
    fallbackError: 'History is unavailable.',
    identity,
    load,
    resource: historyFeedResource,
    version,
  })
  return { resource, view }
}
