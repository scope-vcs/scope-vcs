import { createApiClient } from '@/api/client'
import { apiPath } from './paths'
import { renderReviewFileDiff } from '@/features/code-render/code-render-server'
import type { ApproveRequestChecksInput, ReviewDiffRenderBudget, RequestParams } from './types'
import type { RequestComparisonMode } from './types.generated'
import { ApiRouteTemplates } from './types.generated'
import {
  RequestBacklogPageResponseValidator,
  RequestChecksResponseValidator,
  RequestQueueBootstrapResponseValidator,
  RequestQueuePageResponseValidator,
  RequestRatingResponseValidator,
  RequestRatingsResponseValidator,
  RequestRevisionListResponseValidator,
  RequestPresentationResponseValidator,
  RequestStateResponseValidator,
  RequestChildrenPageResponseValidator,
  ReviewFileDiffResponseValidator,
} from './validators.generated'
import type {
  LoadRequestBacklogInput,
  LoadRequestQueueBootstrapInput,
  LoadRequestQueueInput,
} from './request-inputs'

export async function loadRequestQueueForRequest(data: LoadRequestQueueInput, signal?: AbortSignal) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoRequestQueue, data, {
      section: data.section,
      cursor: data.cursor,
      search: data.search,
      view: data.view,
    }),
    RequestQueuePageResponseValidator,
    { auth: 'optional', signal },
  )
}

export async function loadRequestQueueBootstrapForRequest(
  data: LoadRequestQueueBootstrapInput,
  signal?: AbortSignal,
) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoRequestQueueBootstrap, data, { search: data.search, view: data.view }),
    RequestQueueBootstrapResponseValidator,
    { auth: 'optional', signal },
  )
}

export async function loadRequestBacklogForRequest(data: LoadRequestBacklogInput, signal?: AbortSignal) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoRequestBacklog, data, {
      working: data.working,
      sort: data.sort,
      search: data.search,
      cursor: data.cursor,
      limit: data.limit,
      view: data.view,
    }),
    RequestBacklogPageResponseValidator,
    { auth: 'optional', signal },
  )
}

export async function approveRequestChecks({ expected_head_oid, ...data }: ApproveRequestChecksInput) {
  return createApiClient().post(
    apiPath(ApiRouteTemplates.repoRequestChecksApprove, data),
    RequestChecksResponseValidator,
    { auth: 'required', body: { expected_head_oid } },
  )
}

export type RateRequestInput = RequestParams & {
  score: number
  reason: string
}

export async function loadRequestRatingsForRequest(data: RequestParams, signal?: AbortSignal) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoRequestRatings, data),
    RequestRatingsResponseValidator,
    { auth: 'optional', signal },
  )
}

export async function rateRequestForRequest(data: RateRequestInput) {
  return createApiClient().post(
    apiPath(ApiRouteTemplates.repoRequestRatings, data),
    RequestRatingResponseValidator,
    { auth: 'required', body: { reason: data.reason, score: data.score } },
  )
}

export async function loadRequestRevisionsForRequest(
  data: RequestParams & { commit_oid?: string; revision_id?: string; comparison?: RequestComparisonMode },
) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoRequestRevisions, data, {
      files: 'selected',
      revision: data.revision_id,
      commit: data.commit_oid,
      comparison: data.comparison,
    }),
    RequestRevisionListResponseValidator,
    { auth: 'optional' },
  )
}

export type LoadRequestRevisionDiffInput = RequestParams & {
  budget: ReviewDiffRenderBudget
  comparison: RequestComparisonMode
  commit_oid?: string
  revision_id: string
  path: string
  plain?: boolean
}

export async function loadRequestRevisionFileDiffForRequest(
  data: LoadRequestRevisionDiffInput,
  signal?: AbortSignal,
) {
  const format = data.budget === 'standard' ? 'hunks' : undefined
  let path: string
  if (data.comparison === 'commit') {
    if (!data.commit_oid) throw new Error('Select a commit.')
    path = apiPath(ApiRouteTemplates.repoRequestRevisionCommitFileDiff, data, { path: data.path, format })
  } else {
    path = apiPath(ApiRouteTemplates.repoRequestRevisionFileDiff, data, {
      comparison: data.comparison,
      path: data.path,
      format,
    })
  }
  const diff = await createApiClient().get(path, ReviewFileDiffResponseValidator, { auth: 'optional', signal })
  return renderReviewFileDiff(diff, data.budget, signal, data.plain)
}

export async function loadRequestStateForRequest(data: RequestParams, signal?: AbortSignal) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoRequestState, data),
    RequestStateResponseValidator,
    { auth: 'optional', signal },
  )
}

export function loadRequestChildrenForRequest(data: RequestParams & { cursor: string }, signal?: AbortSignal) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoRequestChildren, data, { cursor: data.cursor }),
    RequestChildrenPageResponseValidator,
    { auth: 'optional', signal },
  )
}

export function loadPresentationForRequest(data: RequestParams, signal: AbortSignal) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoRequestPresentation, data),
    RequestPresentationResponseValidator,
    { auth: 'optional', signal },
  )
}
