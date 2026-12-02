import { useLocation } from '@tanstack/react-router'
import { useEffect } from 'react'
import { requestTabIdFromPath } from './request-tab-model'
import {
  takeRequestTabVisit,
  useRequestTabLaunches,
  useRequestTabStore,
  useRequestTabs,
} from './request-tab-store'

export function useRequestTabRoute(scope: string | null, requestsPath: string) {
  const { hash, pathname, search } = useLocation()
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

  return tabs.find((tab) => tab.id === activeId)?.location ?? null
}
