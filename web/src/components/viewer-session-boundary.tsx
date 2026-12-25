import { useAuth, useClerk } from '@clerk/tanstack-react-start'
import { useRouter } from '@tanstack/react-router'
import { useEffect, useState } from 'react'
import { activateRequestAttachmentDraftViewer } from '@/features/requests/attachments/request-attachment-drafts'
import { routeHasPending, routeNeedsRetry, viewerSessionRefresh } from '@/lib/viewer-session-refresh'
import { VIEWER_CHANGED_EVENT } from '@/lib/page-person'
import { activateViewer, markSessionReady } from '@/lib/viewer-state'

type Router = ReturnType<typeof useRouter>

export function ViewerSessionBoundary() {
  const { isLoaded, userId } = useAuth()
  const { loaded: clerkLoaded } = useClerk()
  const router = useRouter()
  const [renderedViewerId] = useState(() => isLoaded ? userId ?? null : undefined)
  useEffect(() => {
    if (clerkLoaded) markSessionReady()
  }, [clerkLoaded])
  useEffect(() => {
    if (!isLoaded) return
    const viewerId = userId ?? 'anonymous'
    const previous = activateViewer(userId ?? null)
    if (previous !== undefined && previous !== (userId ?? null)) {
      activateRequestAttachmentDraftViewer(viewerId)
      window.dispatchEvent(new Event(VIEWER_CHANGED_EVENT))
    }
    const refresh = viewerSessionRefresh({
      matches: router.state.matches,
      previous,
      renderedViewerId,
      userId: userId ?? null,
    })
    return refresh ? refreshRoutes(router) : undefined
  }, [isLoaded, renderedViewerId, router, userId])
  useEffect(() => {
    if (!clerkLoaded || userId === null) return
    if (routeNeedsRetry(router.state.matches)) {
      return refreshRoutes(router)
    }
    if (!routeHasPending(router.state.matches)) return
    let stopRefresh: (() => void) | undefined
    const unsubscribe = router.subscribe('onResolved', () => {
      if (routeHasPending(router.state.matches)) return
      unsubscribe()
      if (routeNeedsRetry(router.state.matches)) {
        stopRefresh = refreshRoutes(router)
      }
    })
    return () => {
      unsubscribe()
      stopRefresh?.()
    }
  }, [clerkLoaded, router, userId])
  return null
}

function refreshRoutes(router: Router) {
  let active = true
  let pending = false
  const retry = () => {
    if (!active || pending) return
    pending = true
    void router.invalidate({ sync: true }).then(() => {
      if (!active) return
      if (routeNeedsRetry(router.state.matches)) return
      window.removeEventListener('focus', retry)
      window.removeEventListener('online', retry)
    }).catch(() => {}).finally(() => { pending = false })
  }
  window.addEventListener('focus', retry)
  window.addEventListener('online', retry)
  retry()
  return () => {
    active = false
    window.removeEventListener('focus', retry)
    window.removeEventListener('online', retry)
  }
}
