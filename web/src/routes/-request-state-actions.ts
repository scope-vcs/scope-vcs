import { loadOptionalResource } from '@/api/http'
import { parseLoadRequestChildrenInput, parseLoadRequestStateInput, parseRequestActionInput } from '@/api/request-inputs'
import { loadPresentationForRequest, loadRequestChildrenForRequest, loadRequestStateForRequest } from '@/api/requests'
import type { RequestParams } from '@/api/types'
import { performRequestActionForRequest } from '@/features/requests/detail/request-actions-api'
import type { RequestStateValue } from '@/features/requests/detail/request-state-resource'
import { presentationReply } from '@/features/requests/presentation/presentation-reply'
import { auth } from '@clerk/tanstack-react-start/server'
import { createServerFn } from '@tanstack/react-start'
import { getRequest } from '@tanstack/react-start/server'

export const loadRequestState = createServerFn({ method: 'GET' })
  .validator(parseLoadRequestStateInput)
  .handler(async ({ data }) => {
    const [{ userId }, state, latest] = await Promise.all([
      auth(),
      loadOptionalResource(() => loadRequestStateForRequest(data, getRequest().signal)),
      loadOptionalResource(() => loadPresentationForRequest(data, getRequest().signal)).catch(() => undefined),
    ])
    return { state, presentation: presentationReply(state, latest, data.presentation_version), viewerId: userId }
  })

export async function requestStateForViewer(
  loading: ReturnType<typeof loadRequestState>,
  viewerId: string | null,
): Promise<RequestStateValue> {
  const loaded = await loading
  if (loaded.viewerId !== viewerId) throw new Error('The account changed while loading this request.')
  return { state: loaded.state, presentation: loaded.presentation }
}

export function loadRequestStateForViewer(
  data: RequestParams,
  viewerId: string | null,
  signal: AbortSignal,
  heldPresentationVersion?: number,
): Promise<RequestStateValue> {
  const input = heldPresentationVersion === undefined ? data : { ...data, presentation_version: heldPresentationVersion }
  return requestStateForViewer(loadRequestState({ data: input, signal }), viewerId)
}

export const loadRequestChildren = createServerFn({ method: 'GET' })
  .validator(parseLoadRequestChildrenInput)
  .handler(async ({ data }) => {
    const [{ userId }, children] = await Promise.all([auth(), loadRequestChildrenForRequest(data, getRequest().signal)])
    return { children, viewerId: userId }
  })

export async function loadRequestChildrenForViewer(data: RequestParams & { cursor: string }, viewerId: string | null, signal: AbortSignal) {
  const loaded = await loadRequestChildren({ data, signal })
  if (loaded.viewerId !== viewerId) throw new Error('The account changed while loading this request.')
  return loaded.children
}

export const runRequestAction = createServerFn({ method: 'POST' })
  .validator(parseRequestActionInput)
  .handler(({ data }) => performRequestActionForRequest(data))
