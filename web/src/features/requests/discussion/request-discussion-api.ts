import { createApiClient } from '@/api/client'
import { apiPath } from '@/api/paths'
import type { RequestParams } from '@/api/types'
import {
  ApiRouteTemplates,
  type CreateRequestDiscussionReplyRequest,
  type CreateRequestDiscussionRequest,
  type RequestDiscussionRepliesPageResponse,
} from '@/api/types.generated'
import {
  RequestActivityPageResponseValidator,
  RequestDiscussionChangesResponseValidator,
  RequestDiscussionMutationResponseValidator,
  RequestDiscussionPageResponseValidator,
  RequestDiscussionReadResponseValidator,
  RequestDiscussionRepliesPageResponseValidator,
  RequestDiscussionReplyMutationResponseValidator,
  RequestMutationResponseValidator,
} from '@/api/validators.generated'

export type LoadDiscussionsInput = RequestParams & {
  commit_oid?: string
  cursor?: string
  discussion_id?: string
  include_carried_line_anchors?: boolean
  include_revision_anchor?: boolean
  limit?: number
  revision_id?: string
}

export type LoadRepliesInput = RequestParams & {
  before?: number
  discussion_id: string
  reply?: string
}

export type RequestDiscussionActionInput = RequestParams & {
  discussion_id: string
}

export type CreateDiscussionInput = RequestParams & CreateRequestDiscussionRequest
export type CreateReplyInput = RequestDiscussionActionInput & CreateRequestDiscussionReplyRequest
export type MarkDiscussionReadInput = RequestDiscussionActionInput & {
  through_position: number
}
export type UpdateDescriptionInput = RequestParams & {
  description_markdown: string
  expected_description_markdown: string
}

export const REQUEST_ACTIVITY_PAGE_SIZE = 50

export type RequestDiscussionRepliesPage = RequestDiscussionRepliesPageResponse

export async function loadRequestDiscussionsForRequest(
  data: LoadDiscussionsInput,
  options?: { signal?: AbortSignal; maxResponseBytes?: number },
) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoRequestDiscussions, data, {
      commit: data.commit_oid,
      cursor: data.cursor,
      discussion: data.discussion_id,
      include_carried_line_anchors: data.include_carried_line_anchors ? 'true' : undefined,
      include_revision_anchor: data.include_revision_anchor ? 'true' : undefined,
      limit: data.limit ?? 25,
      revision: data.revision_id,
    }),
    RequestDiscussionPageResponseValidator,
    { auth: 'optional', ...options },
  )
}

export async function loadRequestDiscussionRepliesForRequest(data: LoadRepliesInput) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoRequestDiscussionReplies, data, { before: data.before, limit: 50, reply: data.reply }),
    RequestDiscussionRepliesPageResponseValidator,
    { auth: 'optional' },
  )
}

export async function loadRequestDiscussionChangesForRequest(data: RequestParams & { after: number }) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoRequestDiscussionChanges, data, { after: data.after, limit: 100 }),
    RequestDiscussionChangesResponseValidator,
    { auth: 'optional' },
  )
}

export async function loadRequestActivityForRequest(data: RequestParams) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoRequestActivity, data, { latest: 'true', limit: REQUEST_ACTIVITY_PAGE_SIZE }),
    RequestActivityPageResponseValidator,
    { auth: 'optional' },
  )
}

export async function createRequestDiscussionForRequest({
  anchor,
  body_markdown,
  client_discussion_id,
  ...data
}: CreateDiscussionInput) {
  return createApiClient().post(
    apiPath(ApiRouteTemplates.repoRequestDiscussions, data),
    RequestDiscussionMutationResponseValidator,
    { auth: 'required', body: { anchor, body_markdown, client_discussion_id } },
  )
}

export async function createRequestDiscussionReplyForRequest(data: CreateReplyInput) {
  return postRequestDiscussionReply(data, ApiRouteTemplates.repoRequestDiscussionReplies)
}

export async function transitionRequestDiscussionForRequest(
  data: RequestDiscussionActionInput,
  transition: 'resolve' | 'reopen',
) {
  const route = transition === 'resolve'
    ? ApiRouteTemplates.repoRequestDiscussionResolve
    : ApiRouteTemplates.repoRequestDiscussionReopen
  return createApiClient().post(
    apiPath(route, data),
    RequestDiscussionMutationResponseValidator,
    { auth: 'required' },
  )
}

export async function reopenAndReplyToRequestDiscussionForRequest(data: CreateReplyInput) {
  return postRequestDiscussionReply(data, ApiRouteTemplates.repoRequestDiscussionReopenAndReply)
}

function postRequestDiscussionReply(
  { body_markdown, client_reply_id, reply_to_reply_id, wait_after_reply, ...data }: CreateReplyInput,
  route: string,
) {
  return createApiClient().post(
    apiPath(route, data),
    RequestDiscussionReplyMutationResponseValidator,
    { auth: 'required', body: { body_markdown, client_reply_id, reply_to_reply_id, wait_after_reply } },
  )
}

export async function markRequestDiscussionReadForRequest({ through_position, ...data }: MarkDiscussionReadInput) {
  return createApiClient().put(
    apiPath(ApiRouteTemplates.repoRequestDiscussionRead, data),
    RequestDiscussionReadResponseValidator,
    { auth: 'required', body: { through_position } },
  )
}

export async function updateRequestDescriptionForRequest({
  description_markdown,
  expected_description_markdown,
  ...data
}: UpdateDescriptionInput) {
  return createApiClient().patch(
    apiPath(ApiRouteTemplates.repoRequest, data),
    RequestMutationResponseValidator,
    { auth: 'required', body: { description_markdown, expected_description_markdown } },
  )
}
