import type { RequestParams } from '@/api/types'
import type { ViewId } from '@/api/types.generated'
import type { LoadRequestRevisionDiffInput } from '@/api/requests'
import { historyDiffCacheKey } from '@/features/history/history-resource-cache'
import type { requestChangesPresentation } from './request-changes-model'

export function requestChangesSelectedDiff({ params, repoId, scope, shown, view }: {
  params: RequestParams
  repoId: string
  scope: string
  shown: ReturnType<typeof requestChangesPresentation>
  view: ViewId
}): { identity: string; input: Omit<LoadRequestRevisionDiffInput, 'budget'> } | null {
  const { aggregate, mode, selectedCommit, selectedCommitOid, selectedFile, selectedRevision } = shown
  if (!selectedCommit || !selectedFile || !selectedRevision) return null
  return {
    identity: historyDiffCacheKey({
      scope,
      view,
      commit: selectedCommit.projected_id,
      generation: selectedCommitOid ? `${selectedRevision.position}` : `${aggregate?.base_oid ?? ''}:${aggregate?.head_oid ?? ''}`,
      newOid: selectedFile.new_oid,
      oldOid: selectedFile.old_oid,
      path: selectedFile.path,
      repoId,
      revisionKey: `request:${params.request_id}:${selectedRevision.id}:${mode}`,
    }),
    input: {
      ...params,
      comparison: mode,
      commit_oid: selectedCommitOid ?? undefined,
      path: selectedFile.path,
      revision_id: selectedRevision.id,
    },
  }
}
