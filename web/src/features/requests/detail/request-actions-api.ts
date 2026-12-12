import { createApiClient } from '@/api/client'
import { apiPath } from '@/api/paths'
import type { RequestParams } from '@/api/types'
import {
  LeaveRequestResponseValidator,
  RequestCloseResponseValidator,
  RequestInviteeMutationResponseValidator,
  RequestMutationResponseValidator,
} from '@/api/validators.generated'
import type { RequestCloseCommand } from './request-close-model'

export type RequestActionCommand =
  | { action: 'add_invitee'; handle: string }
  | ({ action: 'close' } & Partial<RequestCloseCommand>)
  | { action: 'leave' }
  | { action: 'reopen' }
  | { action: 'release_work' }
  | { action: 'start_work' }
  | { action: 'merge'; expected_head_oid: string }
  | { action: 'submit' }
  | { action: 'remove_invitee'; handle: string }

export type RequestActionInput = RequestParams & RequestActionCommand

export type RequestActionResult = {
  deleted: boolean
  synchronizationError?: string
}

export async function performRequestActionForRequest(
  input: RequestActionInput,
): Promise<RequestActionResult> {
  const api = createApiClient()
  const auth = 'required'
  const mutate = (method: 'post' | 'delete', path: string, body?: unknown) =>
    api[method](path, RequestMutationResponseValidator, { auth, body })

  switch (input.action) {
    case 'submit':
      await mutate('post', apiPath('repoRequestSubmit', input), {})
      break
    case 'reopen':
      await mutate('post', apiPath('repoRequestReopen', input))
      break
    case 'merge':
      await mutate('post', apiPath('repoRequestMerge', input), { expected_head_oid: input.expected_head_oid })
      break
    case 'close': {
      const { reason, named_request } = input
      const result = await api.delete(
        apiPath('repoRequest', input, { reason, named_request }),
        RequestCloseResponseValidator,
        { auth },
      )
      return { deleted: result.deleted }
    }
    case 'start_work':
    case 'release_work':
      await mutate(input.action === 'start_work' ? 'post' : 'delete', apiPath('repoRequestWork', input))
      break
    case 'add_invitee':
    case 'remove_invitee':
      await api[input.action === 'add_invitee' ? 'put' : 'delete'](
        apiPath('repoRequestInvitees', input),
        RequestInviteeMutationResponseValidator,
        { auth, body: { handle: input.handle } },
      )
      break
    case 'leave':
      await api.delete(apiPath('repoRequestInviteesMe', input), LeaveRequestResponseValidator, { auth })
      break
  }
  return { deleted: false }
}
