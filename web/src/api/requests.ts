import { createApiClient } from '@/api/client'
import { apiPath } from './paths'
import { renderReviewFileDiff } from '@/features/code-render/code-render-server'
import type { ApproveRequestChecksInput, ReviewDiffRenderBudget, ReviewFileDiff, RequestParams } from './types'
import type {
  RequestBacklogPageResponse,
  RequestChecksResponse,
  RequestComparisonMode,
  RequestQueueBootstrapResponse,
  RequestQueuePageResponse,
  RequestRatingResponse,
  RequestRatingsResponse,
  RequestRevisionListResponse,
} from './types.generated'
import {
  RequestBacklogPageResponseValidator,
  RequestChecksResponseValidator,
  RequestQueueBootstrapResponseValidator,
  RequestQueuePageResponseValidator,
  RequestRatingResponseValidator,
  RequestRatingsResponseValidator,
  RequestRevisionListResponseValidator,
  RequestStateResponseValidator,
  RequestChildrenPageResponseValidator,
  ReviewFileDiffResponseValidator,
} from './validators.generated'
import type { LoadRequestBacklogInput } from './request-backlog-input'
import { reviewDiffFormat } from './review-diff-budget-input'
import type {
  LoadRequestQueueBootstrapInput,
  LoadRequestQueueInput,
} from './request-queue-input'

export async function loadRequestQueueForRequest(
  data: LoadRequestQueueInput,
  signal?: AbortSignal,
): Promise<RequestQueuePageResponse> {
  return createApiClient().get(
    apiPath('repoRequestQueue', data, {
      section: data.section, cursor: data.cursor, search: data.search, view: data.view,
    }),
    RequestQueuePageResponseValidator,
    { auth: 'optional', signal },
  )
}

export async function loadRequestQueueBootstrapForRequest(
  data: LoadRequestQueueBootstrapInput,
  signal?: AbortSignal,
): Promise<RequestQueueBootstrapResponse> {
  return createApiClient().get(
    apiPath('repoRequestQueueBootstrap', data, { search: data.search, view: data.view }),
    RequestQueueBootstrapResponseValidator,
    { auth: 'optional', signal },
  )
}

export async function loadRequestBacklogForRequest(
  data: LoadRequestBacklogInput,
  signal?: AbortSignal,
): Promise<RequestBacklogPageResponse> {
  const { working, sort, search, cursor, limit, view } = data
  return createApiClient().get(
    apiPath('repoRequestBacklog', data, { working, sort, search, cursor, limit, view }),
    RequestBacklogPageResponseValidator,
    { auth: 'optional', signal },
  )
}

export async function approveRequestChecks(
  data: ApproveRequestChecksInput,
): Promise<RequestChecksResponse> {
  return createApiClient().post(
    apiPath('repoRequestChecksApprove', data),
    RequestChecksResponseValidator,
    { auth: 'required', body: { expected_head_oid: data.expected_head_oid } },
  )
}

export type RateRequestInput = RequestParams & {
  score: number
  reason: string
}

export async function loadRequestRatingsForRequest(
  data: RequestParams,
  signal?: AbortSignal,
): Promise<RequestRatingsResponse> {
  return createApiClient().get(
    apiPath('repoRequestRatings', data),
    RequestRatingsResponseValidator,
    { auth: 'optional', signal },
  )
}

export async function rateRequestForRequest(
  data: RateRequestInput,
): Promise<RequestRatingResponse> {
  return createApiClient().post(
    apiPath('repoRequestRatings', data),
    RequestRatingResponseValidator,
    {
      auth: 'required',
      body: { reason: data.reason, score: data.score },
    },
  )
}

export async function loadRequestRevisionsForRequest(
  data: RequestParams & { commit_oid?: string; revision_id?: string; comparison?: RequestComparisonMode },
): Promise<RequestRevisionListResponse> {
  return createApiClient().get(
    apiPath('repoRequestRevisions', data, {
      files: 'selected',
      revision: data.revision_id,
      commit: data.commit_oid,
      comparison: data.comparison,
    }),
    RequestRevisionListResponseValidator,
    { auth: 'optional' },
  )
}

export type { RequestComparisonMode } from './types.generated'

export type LoadRequestRevisionDiffInput = RequestParams & {
  budget: ReviewDiffRenderBudget
  comparison: RequestComparisonMode
  commit_oid?: string
  revision_id: string
  path: string
}

export async function loadRequestRevisionFileDiffForRequest(
  data: LoadRequestRevisionDiffInput,
  signal?: AbortSignal,
): Promise<ReviewFileDiff> {
  const { comparison, commit_oid, path, budget } = data
  const format = reviewDiffFormat(budget)
  let url: string
  if (comparison === 'commit') {
    if (!commit_oid) throw new Error('Select a commit.')
    url = apiPath('repoRequestRevisionCommitFileDiff', { ...data, commit_oid }, { path, format })
  } else {
    url = apiPath('repoRequestRevisionFileDiff', data, { comparison, path, format })
  }
  const diff = await createApiClient().get(url, ReviewFileDiffResponseValidator, { auth: 'optional', signal })
  return renderReviewFileDiff(diff, budget, signal)
}

export async function loadRequestStateForRequest(
  data: RequestParams,
  signal?: AbortSignal,
) {
  return createApiClient().get(
    apiPath('repoRequestState', data),
    RequestStateResponseValidator,
    { auth: 'optional', signal },
  )
}

export function loadRequestChildrenForRequest(data: RequestParams & { cursor: string }, signal?: AbortSignal) {
  return createApiClient().get(
    apiPath('repoRequestChildren', data, { cursor: data.cursor }),
    RequestChildrenPageResponseValidator,
    { auth: 'optional', signal },
  )
}
