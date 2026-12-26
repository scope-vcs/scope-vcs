import { isNotFoundError, loadOptionalResource } from '@/api/http'
import { loadRepoHomeForRequest, loadRepoLiveStateForRequest } from '@/api/repo-detail'
import { parseRepoParams } from '@/api/input-primitives'
import type { RepoParams } from '@/api/types'
import {
  acceptRepoSummary,
  repoSummaryIdentity,
  repoSummaryResource,
  type RepoSummaryLoadResult,
} from '@/features/repo-detail/repo-summary-resource'
import { fetchRepoResource, isRetryableRepoError } from '@/features/repo-detail/repo-resource-fetch'
import { replaceEqualDeep } from '@/lib/structural-sharing'
import { notFound } from '@tanstack/react-router'
import { createServerFn } from '@tanstack/react-start'

export const loadRepoHome = createServerFn({ method: 'GET' })
  .validator((input: unknown) => ({
    ...parseRepoParams(input),
    shared: (input as { shared?: unknown }).shared === true,
  }))
  .handler(({ data }) => loadOptionalResource(() => loadRepoHomeForRequest(data)))

const loadRepoLiveState = createServerFn({ method: 'GET' })
  .validator(parseRepoParams)
  .handler(async ({ data }): Promise<RepoSummaryLoadResult> => {
    try {
      return { live: await loadRepoLiveStateForRequest(data) }
    } catch (error) {
      if (isNotFoundError(error)) notFound({ throw: true })
      if (isRetryableRepoError(error)) {
        return { unavailable: 'Repository refresh is temporarily unavailable.' }
      }
      throw error
    }
  })

export async function loadRepoSummaryState({ owner, repo }: RepoParams, signal: AbortSignal) {
  const live = acceptRepoSummary(await loadRepoLiveState({ data: { owner, repo }, fetch: fetchRepoResource, signal }))
  return replaceEqualDeep(repoSummaryResource.peek(repoSummaryIdentity({ owner, repo })), live)
}
