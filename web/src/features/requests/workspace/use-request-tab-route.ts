import { useRouter, useRouterState } from '@tanstack/react-router'
import { useEffect } from 'react'
import { requestTabIdFromPath } from './request-tab-model'
import {
  takeRequestTabVisit,
  useRequestTabLaunches,
  useRequestTabStore,
  useRequestTabs,
} from './request-tab-store'

export function useRequestTabRoute(scope: string | null, requestsPath: string) {
  const router = useRouter()
  const { hash, pathname, search } = useRouterState({
    select: (state) => state.resolvedLocation ?? state.location,
  })
  const store = useRequestTabStore(scope)
  const { activeId, tabs } = useRequestTabs(scope)
  const launches = useRequestTabLaunches()
  const inRequests = pathname === requestsPath || pathname.startsWith(`${requestsPath}/`)
  const requestId = requestTabIdFromPath(requestsPath, pathname)

  useEffect(() => {
    if (!store || !inRequests) return
    store.visit(
      requestId,
      { hash, pathname, search },
      requestId ? takeRequestTabVisit(pathname) : 'preview',
    )
  }, [hash, inRequests, launches, pathname, requestId, search, store])

  useEffect(() => {
    if (!store || !inRequests) return
    return store.onActiveClosed((next) => {
      if (next) {
        void router.navigate({
          to: next.location.pathname,
          search: next.location.search,
          hash: next.location.hash,
        })
      } else {
        void router.navigate({ to: requestsPath })
      }
    })
  }, [inRequests, requestsPath, router, store])

  return tabs.find((tab) => tab.id === activeId)?.location ?? null
}
