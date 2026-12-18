import { repoViews } from '@/api/repo-views'
import type { RepoLiveState, RepoParams } from '@/api/types'
import type { ViewId } from '@/api/types.generated'
import { ROUTE_DATA_BUDGET_MS } from '@/lib/route-data'
import { whenViewerActive } from '@/lib/viewer-state'
import { loadRepoSummaryState } from '@/routes/-repo-summary-actions'
import { repoChangeGeneration } from './repo-resource'
import { repoResourceScope } from './repo-resource-scope'
import { loadRepoSummary, repoSummaryIdentity } from './repo-summary-resource'
import { resolveViewingAs } from './viewing-as'

export type RepoRouteContext = {
  current: () => boolean
  deadline: number
  live: RepoLiveState
  scope: string
  view: ViewId
  viewerId: string | null
}

export async function loadRepoRouteContext(params: RepoParams, requestedView: ViewId | undefined): Promise<RepoRouteContext | null> {
  const generation = repoChangeGeneration()
  const identity = repoSummaryIdentity(params)
  const summary = (signal: AbortSignal) => loadRepoSummaryState(params, signal)
  await loadRepoSummary(identity, summary)
  const deadline = Date.now() + ROUTE_DATA_BUDGET_MS
  const viewerId = await whenViewerActive(ROUTE_DATA_BUDGET_MS)
  if (viewerId === undefined) return null
  const live = await loadRepoSummary(identity, summary)
  return {
    current: () => repoChangeGeneration() === generation,
    deadline,
    live,
    scope: repoResourceScope(live.repo, viewerId),
    view: resolveViewingAs(repoViews(live.repo), live.repo.access.view, requestedView),
    viewerId,
  }
}
