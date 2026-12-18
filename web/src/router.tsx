import { createRouter } from '@tanstack/react-router'
import { createIsomorphicFn } from '@tanstack/react-start'
import { getRequestHeader } from '@tanstack/react-start/server'
import { MAIN_CONTENT_ID } from './components/main-content'
import { endFirstLoad, PendingSurface } from './components/pending-surface'
import { checkRouteData } from './lib/route-data'
import { routeTree } from './routeTree.gen'
import { CSP_NONCE_HEADER } from './server/security-headers'

const responseScriptNonce = createIsomorphicFn()
  .server(() => getRequestHeader(CSP_NONCE_HEADER))
  .client(() => undefined)

export function getRouter() {
  checkRouteData(import.meta.env.DEV)
  let renderedEntry: string | undefined
  const router = createRouter({
    routeTree,
    defaultPendingComponent: PendingSurface,
    defaultPendingMinMs: 250,
    defaultPendingMs: 1_000,
    defaultPreload: 'intent',
    scrollRestoration: ({ location }) => {
      const entry = location.state.__TSR_key ?? location.href
      const entering = entry !== renderedEntry
      renderedEntry = entry
      return entering
    },
    scrollToTopSelectors: [`#${MAIN_CONTENT_ID}`],
    ssr: { nonce: responseScriptNonce() },
  })
  const unsubscribe = router.subscribe('onResolved', () => {
    endFirstLoad()
    unsubscribe()
  })
  return router
}

declare module '@tanstack/react-router' {
  interface Register {
    router: ReturnType<typeof getRouter>
  }
}
