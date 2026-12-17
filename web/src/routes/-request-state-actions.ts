import { loadOptionalResource } from '@/api/http'
import { parseLoadRequestChildrenInput, parseRequestActionInput, parseRequestParams } from '@/api/request-inputs'
import { loadPresentationForRequest, loadRequestChildrenForRequest, loadRequestStateForRequest } from '@/api/requests'
import type { RequestParams } from '@/api/types'
import { performRequestActionForRequest } from '@/features/requests/detail/request-actions-api'
import type { RequestStateValue } from '@/features/requests/detail/request-state-resource'
import { auth } from '@clerk/tanstack-react-start/server'
import { createServerFn } from '@tanstack/react-start'
import { getRequest } from '@tanstack/react-start/server'

export const loadRequestState = createServerFn({ method: 'GET' })
  .validator(parseRequestParams)
  .handler(async ({ data }) => {
    const [{ userId }, state, layout] = await Promise.all([
      auth(),
      loadOptionalResource(() => loadRequestStateForRequest(data, getRequest().signal)),
      loadOptionalResource(() => loadPresentationForRequest(data, getRequest().signal)).catch(() => undefined),
    ])
    const presentation = state && layout && layout.revision_id === state.auto_merge.revision_id
      ? layout.presentation : null
    return { state, presentation: state && layout === undefined ? undefined : presentation, viewerId: userId }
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
): Promise<RequestStateValue> {
  return requestStateForViewer(loadRequestState({ data, signal }), viewerId)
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
