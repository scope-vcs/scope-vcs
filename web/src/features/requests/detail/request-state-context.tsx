import type { RequestParams } from '@/api/types'
import type { RequestPresentation, RequestStateResponse } from '@/api/types.generated'
import { repoResourceScope } from '@/features/repo-detail/repo-resource-scope'
import { useRepoLayout } from '@/features/repo-detail/repo-layout-context'
import { useCachedResource, useRetryOnReconnect } from '@/lib/use-cached-resource'
import { loadRequestChildrenForViewer, loadRequestStateForViewer } from '@/routes/-request-state-actions'
import { useAuth } from '@clerk/tanstack-react-start'
import { createContext, use, useCallback, useMemo, type ReactNode } from 'react'
import { reloadRequestStateValue, requestStateIdentity, requestStateResource } from './request-state-resource'

type RequestStateContextValue = {
  error: string | null
  identity: string
  retry: () => void
  scope: string
  state: RequestStateResponse | null
  presentation: RequestPresentation | null
  unavailable: boolean
  viewerId: string | null
}

const RequestStateContext = createContext<RequestStateContextValue | null>(null)

export function RequestStateProvider({ children, loadedViewerId, params }: {
  children: ReactNode
  loadedViewerId: string | null
  params: RequestParams
}) {
  const live = useRepoLayout()
  const { isLoaded, userId } = useAuth()
  const viewerId = isLoaded ? userId ?? null : loadedViewerId
  const scope = repoResourceScope(live.repo, viewerId)
  const identity = requestStateIdentity(scope, params.request_id)
  const load = useCallback((signal: AbortSignal) => reloadRequestStateValue(identity, (stateSignal, held) => loadRequestStateForViewer(params, viewerId, stateSignal, held), (cursor, childSignal) => loadRequestChildrenForViewer({ ...params, cursor }, viewerId, childSignal), signal), [identity, params, viewerId])
  const resource = useCachedResource({
    fallbackError: 'Request state is unavailable.',
    identity,
    load,
    resource: requestStateResource,
  })
  useRetryOnReconnect(resource)
  const { error, retry, value } = resource
  const context = useMemo<RequestStateContextValue>(() => ({
    error,
    identity,
    retry,
    scope,
    state: value?.state ?? null,
    presentation: value?.presentation ?? null,
    unavailable: value !== null && value.state === null,
    viewerId,
  }), [error, identity, retry, scope, value, viewerId])
  return <RequestStateContext value={context}>{children}</RequestStateContext>
}

export function useRequestState() {
  const value = use(RequestStateContext)
  if (!value) throw new Error('Request state is unavailable outside its route.')
  return value
}
