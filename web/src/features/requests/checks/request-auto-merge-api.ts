import { createApiClient } from '@/api/client'
import { apiPath } from '@/api/paths'
import type { RequestParams } from '@/api/types'
import type {
  AuthorizeRequestAutoMergeRequest,
  CancelRequestAutoMergeRequest,
} from '@/api/types.generated'
import { ApiRouteTemplates } from '@/api/types.generated'
import { RequestAutoMergeResponseValidator } from '@/api/validators.generated'

export type AuthorizeRequestAutoMergeInput = RequestParams & AuthorizeRequestAutoMergeRequest

export type CancelRequestAutoMergeInput = RequestParams & CancelRequestAutoMergeRequest

export async function authorizeRequestAutoMergeForRequest({
  expected_head_oid,
  expected_revision_id,
  ...input
}: AuthorizeRequestAutoMergeInput) {
  return createApiClient().post(
    apiPath(ApiRouteTemplates.repoRequestAutoMerge, input),
    RequestAutoMergeResponseValidator,
    { auth: 'required', body: { expected_head_oid, expected_revision_id } },
  )
}

export async function cancelRequestAutoMergeForRequest({ expected_intent_id, ...input }: CancelRequestAutoMergeInput) {
  return createApiClient().delete(
    apiPath(ApiRouteTemplates.repoRequestAutoMerge, input),
    RequestAutoMergeResponseValidator,
    { auth: 'required', body: { expected_intent_id } },
  )
}
