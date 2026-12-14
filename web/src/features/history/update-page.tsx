import type { RepoParams, ReviewDiffRenderBudget } from '@/api/types'
import { WorkbenchPane } from '@/components/page-header'
import { useRepoLayout, useRepoScope } from '@/features/repo-detail/repo-layout-context'
import { isCodeUpdate } from '@/features/repo-search/repository-search-model'
import { useReviewFileDiffResource } from '@/features/review/review-file-diff-resource'
import { displayRouteFilePath } from '@/lib/route-file'
import { useCachedResource } from '@/lib/use-cached-resource'
import { loadHistoryEntry, loadHistoryEntryFileDiff } from '@/routes/-repo-history-actions'
import { useNavigate } from '@tanstack/react-router'
import { useCallback } from 'react'
import { HistoryEntryDetailPanel } from './history-entry-detail'
import {
  historyDiffResource,
  historyEntryCacheKey,
  historyEntryDiffCacheKey,
  historyEntryResource,
  readHistoryDiffScroll,
  writeHistoryDiffScroll,
} from './history-resource-cache'
import { resourceToDiffState, type CommitFileDiffState } from './history-state'
import type { HistoryVisibilityChange } from './changed-paths-model'
import { UpdateNavigation } from './update-navigation'
import { RepoViewingAsPicker, useViewingAs } from '../repo-detail/use-viewing-as'
import type { UpdateSearch } from './update-search'
import type { HistoryEntryDetailResponse } from '@/api/types.generated'

type UpdatePageProps = {
  params: RepoParams & { entryId: string }
  search: UpdateSearch
}

export function UpdatePage(props: UpdatePageProps) {
  const {
    closeDiff,
    diffIdentity,
    entryResource,
    fileDiffState,
    retryDiff,
    selectFile,
    selectVisibility,
    snapshotFile,
    selectedFilePath,
    selectedVisibilityId,
  } = useUpdatePageModel(props)
  const { params } = props
  const repoParams = { owner: params.owner, repo: params.repo }
  const detail = entryResource.value

  return (
    <WorkbenchPane className="px-(--app-inset)">
      <UpdateNavigation
        snapshot={detail && isCodeUpdate(detail) ? { update: detail.source_id, file: snapshotFile } : undefined}
        viewingAs={<RepoViewingAsPicker compact />}
        newer={detail?.newer_source_id ?? null}
        older={detail?.older_source_id ?? null}
        params={repoParams}
      />
      <HistoryEntryDetailPanel
        diffIdentity={diffIdentity}
        diffScrollTop={readHistoryDiffScroll(diffIdentity)}
        fileDiffState={fileDiffState}
        key={params.entryId}
        onCloseDiff={closeDiff}
        onDiffScroll={(scrollTop) => writeHistoryDiffScroll(diffIdentity, scrollTop)}
        onRetryDetail={entryResource.retry}
        onRetryDiff={retryDiff}
        onSelectFile={selectFile}
        onSelectVisibility={selectVisibility}
        resource={entryResource}
        selectedFilePath={selectedFilePath}
        selectedVisibilityId={selectedVisibilityId}
      />
    </WorkbenchPane>
  )
}

function useUpdatePageModel({ params, search }: UpdatePageProps) {
  const navigate = useNavigate()
  const { repo } = useRepoLayout()
  const scope = useRepoScope(repo)
  const { view } = useViewingAs()
  const { owner, repo: repoName, entryId } = params
  const version = String(repo.content_version)
  const entryIdentity = scope ? historyEntryCacheKey({ scope, view, entry: entryId }) : null
  const loadEntry = useCallback(
    (signal: AbortSignal) => loadHistoryEntry({
      data: { view, entry: entryId, owner, repo: repoName },
      signal,
    }).then((result) => result.entry),
    [view, entryId, owner, repoName],
  )
  const entryResource = useCachedResource({
    fallbackError: 'This update is unavailable.',
    identity: entryIdentity,
    load: loadEntry,
    resource: historyEntryResource,
    version,
  })
  const selectedEntry = entryResource.value
  const { path: selectedFilePath, file: selectedFile, visibilityId: selectedVisibilityId } =
    historyFileSelection(search, selectedEntry)
  const diffIdentity = scope && selectedFile
    ? historyEntryDiffCacheKey({
        scope,
        view,
        entry: entryId,
        visibilityChange: selectedVisibilityId,
        newOid: selectedFile.new_oid,
        oldOid: selectedFile.old_oid,
        path: selectedFile.path,
      })
    : null
  const loadDiff = useCallback(
    (budget: ReviewDiffRenderBudget, signal: AbortSignal) => loadHistoryEntryFileDiff({
      data: {
        budget,
        view,
        entry: entryId,
        owner,
        path: selectedFilePath ?? '',
        repo: repoName,
        visibility_change: selectedVisibilityId,
      },
      signal,
    }),
    [view, entryId, owner, repoName, selectedFilePath, selectedVisibilityId],
  )
  const diffResource = useReviewFileDiffResource({
    fallbackError: 'This file diff is unavailable.',
    identity: diffIdentity,
    load: loadDiff,
    resource: historyDiffResource,
  })
  const missingFile = selectedFilePath !== null && selectedEntry !== null && !selectedFile
  const fileDiffState: CommitFileDiffState = missingFile
    ? { diff: null, error: selectedVisibilityId ? 'This visibility preview is unavailable.' : 'This file is not part of the selected update.', status: 'failed' }
    : resourceToDiffState(diffResource)

  const selectPath = useCallback(
    (path: string | null, visibilityId: string | null = null) => navigate({
      params,
      replace: true,
      resetScroll: false,
      search: (current) => ({
        ...current,
        path: path ?? undefined,
        visibility_change: visibilityId ?? undefined,
      }),
      to: '/$owner/$repo/updates/$entryId',
    }),
    [navigate, params],
  )

  const closeDiff = useCallback(() => void selectPath(null), [selectPath])
  const selectFile = useCallback((path: string) => void selectPath(path), [selectPath])
  const selectVisibility = useCallback(
    (change: HistoryVisibilityChange) => void selectPath(change.path, change.id),
    [selectPath],
  )

  return {
    closeDiff,
    diffIdentity,
    entryResource,
    fileDiffState,
    retryDiff: missingFile ? undefined : diffResource.retry,
    selectFile,
    selectVisibility,
    snapshotFile: selectedFile?.new_oid ? displayRouteFilePath(selectedFile.path) : undefined,
    selectedFilePath,
    selectedVisibilityId,
  }
}

function historyFileSelection(
  search: { path?: string; visibility_change?: string },
  detail: Pick<HistoryEntryDetailResponse, 'files' | 'visibility_changes'> | null,
) {
  const visibilityId = search.visibility_change ?? null
  if (visibilityId) {
    const change = detail?.visibility_changes.find((change) => change.id === visibilityId)
    const path = search.path ?? change?.path ?? null
    return { path, file: change?.path === path ? change.file : null, visibilityId }
  }
  const path = search.path ?? null
  return { path, file: detail?.files.find((file) => file.path === path) ?? null, visibilityId }
}
