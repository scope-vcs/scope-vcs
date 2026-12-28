import type { RequestParams } from '@/api/types'
import { parseLoadRequestRevisionsInput } from '@/api/request-inputs'
import { loadRequestRevisionsForRequest } from '@/api/requests'
import { requestChangesQuery, requestChangesResource, requestChangesSelectionIdentity } from '@/features/requests/changes/request-changes-resource'
import { parseRequestChangesSearch } from '@/features/requests/changes/request-changes-search'
import { createIsomorphicFn } from '@tanstack/react-start'

export const startRequestChanges = createIsomorphicFn()
  .server((data: RequestParams, scope: string, search: Record<string, unknown>) => {
    const { comparison, commit, revision } = parseRequestChangesSearch(search)
    void requestChangesResource.ensure(
      requestChangesSelectionIdentity(scope, data.request_id, revision, commit, comparison),
      '',
      () => loadRequestRevisionsForRequest(parseLoadRequestRevisionsInput({ ...data, ...requestChangesQuery({ comparison, commit, revision }) })),
    )
  })
  .client(() => {})
