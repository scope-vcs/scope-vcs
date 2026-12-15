import { createRequestForRequest, parseCreateRequest } from '@/features/requests/workspace/request-create-api'
import {
  parseApproveRequestChecksInput,
  parseRequestAttentionInput,
  parseLoadRequestBacklogInput,
  type RequestBacklogQuery,
  parseLoadRequestQueueBootstrapInput,
  parseLoadRequestQueueInput,
} from '@/api/request-inputs'
import {
  updateRequestAttentionForRequest,
} from '@/features/requests/workspace/request-attention-api'
import {
  approveRequestChecks,
  loadRequestBacklogForRequest,
  loadRequestQueueBootstrapForRequest,
  loadRequestQueueForRequest,
} from '@/api/requests'
import type { RepoParams } from '@/api/types'
import type { ViewId } from '@/api/types.generated'
import type { LoadRequestBacklogPage } from '@/features/requests/backlog/request-backlog-resource'
import type { RequestQueueLoaders } from '@/features/requests/workspace/request-queue-cache'
import { createServerFn } from '@tanstack/react-start'

const loadRequestQueuePage = createServerFn({ method: 'GET' })
  .validator(parseLoadRequestQueueInput)
  .handler(({ data }) => loadRequestQueueForRequest(data))

const loadRequestQueueBootstrap = createServerFn({ method: 'GET' })
  .validator(parseLoadRequestQueueBootstrapInput)
  .handler(({ data }) => loadRequestQueueBootstrapForRequest(data))

const loadRequestBacklogPage = createServerFn({ method: 'GET' })
  .validator(parseLoadRequestBacklogInput)
  .handler(({ data }) => loadRequestBacklogForRequest(data))

export const updateRequestAttention = createServerFn({ method: 'POST' })
  .validator(parseRequestAttentionInput)
  .handler(({ data }) => updateRequestAttentionForRequest(data))

export function requestQueueLoaders({ owner, repo }: RepoParams, view: ViewId, search: string | null = null): RequestQueueLoaders {
  return {
    bootstrap: (signal) => loadRequestQueueBootstrap({ data: { owner, repo, search, view }, signal }),
    page: (section, cursor, signal) => loadRequestQueuePage({
      data: { owner, repo, section, cursor, search, view },
      signal,
    }),
  }
}

export function requestBacklogPageLoader(
  { owner, repo }: RepoParams,
  view: ViewId,
  query: RequestBacklogQuery,
  limit: number | null = null,
): LoadRequestBacklogPage {
  return (cursor, signal) => loadRequestBacklogPage({
    data: { owner, repo, ...query, cursor, limit, view },
    signal,
  })
}

export const createRequest = createServerFn({ method: 'POST' })
  .validator(parseCreateRequest)
  .handler(({ data }) => createRequestForRequest(data))

export const approveQueueRequestChecks = createServerFn({ method: 'POST' })
  .validator(parseApproveRequestChecksInput)
  .handler(({ data }) => approveRequestChecks(data))
