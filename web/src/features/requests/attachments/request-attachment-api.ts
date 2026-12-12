import { createApiClient } from '@/api/client'
import { apiPath } from '@/api/paths'
import type { RequestParams } from '@/api/types'
import {
  ApiRouteTemplates,
  type FinishRequestAttachmentRequest,
  type PrepareRequestAttachmentRequest,
  type RetryRequestAttachmentRequest,
} from '@/api/types.generated'
import {
  PrepareRequestAttachmentResponseValidator,
  RequestAttachmentLimitsResponseValidator,
  RequestAttachmentListResponseValidator,
  RequestAttachmentResponseValidator,
} from '@/api/validators.generated'

type RequestAttachmentActionInput = RequestParams & {
  attachment_id: string
}

export type PrepareAttachmentInput = RequestParams & PrepareRequestAttachmentRequest
export type FinishAttachmentInput = RequestAttachmentActionInput & FinishRequestAttachmentRequest
export type RetryAttachmentInput = RequestAttachmentActionInput & RetryRequestAttachmentRequest

export function loadRequestAttachments(
  input: RequestParams,
  signal?: AbortSignal,
) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoRequestAttachments, input),
    RequestAttachmentListResponseValidator,
    { auth: 'optional', signal },
  )
}

export function loadRequestAttachmentLimits(
  input: RequestParams,
  signal?: AbortSignal,
) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoRequestAttachmentLimits, input),
    RequestAttachmentLimitsResponseValidator,
    { auth: 'optional', signal },
  )
}

export function prepareRequestAttachment({ owner, repo, request_id, ...body }: PrepareAttachmentInput) {
  return createApiClient().post(
    apiPath(ApiRouteTemplates.repoRequestAttachmentPrepare, { owner, repo, request_id }),
    PrepareRequestAttachmentResponseValidator,
    { auth: 'required', body },
  )
}

export function finishRequestAttachment({ parts, upload_id, ...input }: FinishAttachmentInput) {
  return createApiClient().post(
    apiPath(ApiRouteTemplates.repoRequestAttachmentFinish, input),
    RequestAttachmentResponseValidator,
    { auth: 'required', body: { parts, upload_id } },
  )
}

export function retryRequestAttachment(input: RetryAttachmentInput) {
  return createApiClient().post(
    apiPath(ApiRouteTemplates.repoRequestAttachmentRetry, input),
    RequestAttachmentResponseValidator,
    { auth: 'required', body: { operation_id: input.operation_id } },
  )
}
