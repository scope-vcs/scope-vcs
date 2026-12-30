import type { RepoParams } from '@/api/types'
import type { ViewId } from '@/api/types.generated'
import type { RepoRouteContext } from '@/features/repo-detail/repo-route-context'
import { loadHistoryEntry } from '@/routes/-repo-history-actions'
import { historyEntryCacheKey, historyEntryResource } from './history-resource-cache'

export type UpdateParams = RepoParams & { entryId: string }

export function loadingUpdate({ owner, repo, entryId }: UpdateParams, view: ViewId) {
  return (signal: AbortSignal) =>
    loadHistoryEntry({ data: { view, entry: entryId, owner, repo }, signal }).then((result) => result.entry)
}

export function preloadUpdate(params: UpdateParams, { live, scope, view }: RepoRouteContext) {
  return historyEntryResource.ensure(
    historyEntryCacheKey({ scope, view, entry: params.entryId }),
    String(live.repo.content_version),
    loadingUpdate(params, view),
  )
}
