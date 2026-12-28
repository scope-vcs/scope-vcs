import { createApiClient } from '@/api/client'
import { apiPath } from '@/api/paths'
import type { RequestParams } from '@/api/types'
import { ApiRouteTemplates } from '@/api/types.generated'
import {
  LeaveRequestResponseValidator,
  RequestCloseResponseValidator,
  RequestInviteeMutationResponseValidator,
  RequestMutationResponseValidator,
  type ApiValidator,
} from '@/api/validators.generated'
import type { RequestCloseCommand } from './request-close-model'

export type RequestActionCommand =
  | { action: 'attach_change'; name: string }
  | { action: 'rename'; title: string }
  | { action: 'add_invitee'; handle: string }
  | ({ action: 'close' } & Partial<RequestCloseCommand>)
  | { action: 'leave' }
  | { action: 'reopen' }
  | { action: 'release_work' }
  | { action: 'start_work' }
  | { action: 'merge'; expected_head_oid: string; expected_alternative_revision_ids: string[] }
  | { action: 'submit' }
  | { action: 'remove_invitee'; handle: string }

export type RequestActionInput = RequestParams & RequestActionCommand

export type RequestActionResult = {
  deleted: boolean
  synchronizationError?: string
}

const REQUEST_ACTION_ROUTES = {
  attach_change: ['post', ApiRouteTemplates.repoRequestChange, RequestMutationResponseValidator],
  rename: ['patch', ApiRouteTemplates.repoRequest, RequestMutationResponseValidator],
  submit: ['post', ApiRouteTemplates.repoRequestSubmit, RequestMutationResponseValidator],
  reopen: ['post', ApiRouteTemplates.repoRequestReopen, RequestMutationResponseValidator],
  merge: ['post', ApiRouteTemplates.repoRequestMerge, RequestMutationResponseValidator],
  start_work: ['post', ApiRouteTemplates.repoRequestWork, RequestMutationResponseValidator],
  release_work: ['delete', ApiRouteTemplates.repoRequestWork, RequestMutationResponseValidator],
  add_invitee: ['put', ApiRouteTemplates.repoRequestInvitees, RequestInviteeMutationResponseValidator],
  remove_invitee: ['delete', ApiRouteTemplates.repoRequestInvitees, RequestInviteeMutationResponseValidator],
  leave: ['delete', ApiRouteTemplates.repoRequestInviteesMe, LeaveRequestResponseValidator],
} as const satisfies Record<
  Exclude<RequestActionCommand['action'], 'close'>,
  readonly ['delete' | 'post' | 'put' | 'patch', string, ApiValidator<unknown>]
>

export async function performRequestActionForRequest(input: RequestActionInput): Promise<RequestActionResult> {
  const api = createApiClient()
  if (input.action === 'close') {
    const result = await api.delete(
      apiPath(ApiRouteTemplates.repoRequest, input, { reason: input.reason, named_request: input.named_request }),
      RequestCloseResponseValidator,
      { auth: 'required' },
    )
    return { deleted: result.deleted }
  }
  const [method, template, validator]: readonly ['delete' | 'post' | 'put' | 'patch', string, ApiValidator<unknown>] =
    REQUEST_ACTION_ROUTES[input.action]
  await api[method](apiPath(template, input), validator, { auth: 'required', body: requestActionBody(input) })
  return { deleted: false }
}

function requestActionBody(input: RequestActionInput) {
  if (input.action === 'attach_change') return { name: input.name }
  if (input.action === 'rename') return { title: input.title }
  if (input.action === 'submit') return {}
  if (input.action === 'merge') return { expected_head_oid: input.expected_head_oid, expected_alternative_revision_ids: input.expected_alternative_revision_ids }
  if (input.action === 'add_invitee' || input.action === 'remove_invitee') return { handle: input.handle }
  return undefined
}
