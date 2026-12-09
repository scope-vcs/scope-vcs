import { createApiClient } from '@/api/client'
import { requestRoute } from './paths'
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
import { ApiRouteTemplates, buildApiPath } from './types.generated'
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
import { setReviewDiffFormat } from './review-diff-budget-input'
import type {
  LoadRequestQueueBootstrapInput,
  LoadRequestQueueInput,
} from './request-queue-input'

export async function loadRequestQueueForRequest(
  data: LoadRequestQueueInput,
  signal?: AbortSignal,
): Promise<RequestQueuePageResponse> {
  return createApiClient().get(
    requestQueuePath(data),
    RequestQueuePageResponseValidator,
    { auth: 'optional', signal },
  )
}

export async function loadRequestQueueBootstrapForRequest(
  data: LoadRequestQueueBootstrapInput,
  signal?: AbortSignal,
): Promise<RequestQueueBootstrapResponse> {
  return createApiClient().get(
    requestQueueScopedPath(ApiRouteTemplates.repoRequestQueueBootstrap, data),
    RequestQueueBootstrapResponseValidator,
    { auth: 'optional', signal },
  )
}

export async function loadRequestBacklogForRequest(
  data: LoadRequestBacklogInput,
  signal?: AbortSignal,
): Promise<RequestBacklogPageResponse> {
  const path = buildApiPath(ApiRouteTemplates.repoRequestBacklog, {
    owner: data.owner,
    repo: data.repo,
  })
  const search = new URLSearchParams({ working: data.working, sort: data.sort })
  if (data.search) search.set('search', data.search)
  if (data.cursor) search.set('cursor', data.cursor)
  if (data.limit) search.set('limit', String(data.limit))
  if (data.view) search.set('view', data.view)
  return createApiClient().get(
    `${path}?${search}`,
    RequestBacklogPageResponseValidator,
    { auth: 'optional', signal },
  )
}

export async function approveRequestChecks(
  data: ApproveRequestChecksInput,
): Promise<RequestChecksResponse> {
  return createApiClient().post(
    requestRoute(ApiRouteTemplates.repoRequestChecksApprove, data),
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
    requestRoute(ApiRouteTemplates.repoRequestRatings, data),
    RequestRatingsResponseValidator,
    { auth: 'optional', signal },
  )
}

export async function rateRequestForRequest(
  data: RateRequestInput,
): Promise<RequestRatingResponse> {
  return createApiClient().post(
    requestRoute(ApiRouteTemplates.repoRequestRatings, data),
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
  const search = new URLSearchParams({ files: 'selected' })
  if (data.revision_id) search.set('revision', data.revision_id)
  if (data.commit_oid) search.set('commit', data.commit_oid)
  if (data.comparison) search.set('comparison', data.comparison)
  const path = requestRoute(ApiRouteTemplates.repoRequestRevisions, data)
  return createApiClient().get(
    `${path}?${search}`,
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
  if (data.comparison === 'commit') {
    if (!data.commit_oid) throw new Error('Select a commit.')
    return loadRequestRevisionCommitFileDiffForRequest({ ...data, commit_oid: data.commit_oid }, signal)
  }
  const path = buildApiPath(ApiRouteTemplates.repoRequestRevisionFileDiff, {
    owner: data.owner,
    repo: data.repo,
    request_id: data.request_id,
    revision_id: data.revision_id,
  })
  const search = new URLSearchParams({ comparison: data.comparison, path: data.path })
  setReviewDiffFormat(search, data.budget)
  const diff = await createApiClient().get(
    `${path}?${search}`,
    ReviewFileDiffResponseValidator,
    { auth: 'optional', signal },
  )
  return renderReviewFileDiff(diff, data.budget, signal)
}

export type LoadRequestRevisionCommitInput = RequestParams & {
  commit_oid: string
  revision_id: string
}

async function loadRequestRevisionCommitFileDiffForRequest(
  data: LoadRequestRevisionCommitInput & { budget: ReviewDiffRenderBudget; path: string },
  signal?: AbortSignal,
): Promise<ReviewFileDiff> {
  const path = requestRevisionCommitRoute(
    ApiRouteTemplates.repoRequestRevisionCommitFileDiff,
    data,
  )
  const search = new URLSearchParams({ path: data.path })
  setReviewDiffFormat(search, data.budget)
  const diff = await createApiClient().get(
    `${path}?${search}`,
    ReviewFileDiffResponseValidator,
    { auth: 'optional', signal },
  )

  return renderReviewFileDiff(diff, data.budget, signal)
}

function requestQueuePath(data: LoadRequestQueueInput) {
  return requestQueueScopedPath(ApiRouteTemplates.repoRequestQueue, data, {
    section: data.section,
    ...data.cursor ? { cursor: data.cursor } : {},
  })
}

function requestQueueScopedPath(
  template: string,
  data: LoadRequestQueueBootstrapInput,
  extra: Record<string, string> = {},
) {
  const path = buildApiPath(template, { owner: data.owner, repo: data.repo })
  const search = new URLSearchParams(extra)
  if (data.search) search.set('search', data.search)
  if (data.view) search.set('view', data.view)
  const query = search.toString()
  return query ? `${path}?${query}` : path
}

function requestRevisionCommitRoute(
  template: string,
  data: LoadRequestRevisionCommitInput,
) {
  return buildApiPath(template, {
    commit_oid: data.commit_oid,
    owner: data.owner,
    repo: data.repo,
    request_id: data.request_id,
    revision_id: data.revision_id,
  })
}

export async function loadRequestStateForRequest(
  data: RequestParams,
  signal?: AbortSignal,
) {
  return createApiClient().get(
    requestRoute(ApiRouteTemplates.repoRequestState, data),
    RequestStateResponseValidator,
    { auth: 'optional', signal },
  )
}

export function loadRequestChildrenForRequest(data: RequestParams & { cursor: string }, signal?: AbortSignal) {
  const path = requestRoute(ApiRouteTemplates.repoRequestChildren, data)
  const search = new URLSearchParams({ cursor: data.cursor })
  return createApiClient().get(`${path}?${search}`, RequestChildrenPageResponseValidator, { auth: 'optional', signal })
}
