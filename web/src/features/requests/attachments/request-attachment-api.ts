import { createApiClient } from '@/api/client'
import { apiPath } from '@/api/paths'
import type { RequestParams } from '@/api/types'
import {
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
    apiPath('repoRequestAttachments', input),
    RequestAttachmentListResponseValidator,
    { auth: 'optional', signal },
  )
}

export function loadRequestAttachmentLimits(
  input: RequestParams,
  signal?: AbortSignal,
) {
  return createApiClient().get(
    apiPath('repoRequestAttachmentLimits', input),
    RequestAttachmentLimitsResponseValidator,
    { auth: 'optional', signal },
  )
}

export function prepareRequestAttachment(input: PrepareAttachmentInput) {
  return createApiClient().post(
    apiPath('repoRequestAttachmentPrepare', input),
    PrepareRequestAttachmentResponseValidator,
    {
      auth: 'required',
      body: {
        declared_media_type: input.declared_media_type,
        filename: input.filename,
        operation_id: input.operation_id,
        sha256: input.sha256,
        size_bytes: input.size_bytes,
        target: input.target,
      },
    },
  )
}

export function finishRequestAttachment(input: FinishAttachmentInput) {
  return createApiClient().post(
    apiPath('repoRequestAttachmentFinish', input),
    RequestAttachmentResponseValidator,
    {
      auth: 'required',
      body: { parts: input.parts, upload_id: input.upload_id },
    },
  )
}

export function retryRequestAttachment(input: RetryAttachmentInput) {
  return createApiClient().post(
    apiPath('repoRequestAttachmentRetry', input),
    RequestAttachmentResponseValidator,
    { auth: 'required', body: { operation_id: input.operation_id } },
  )
}
