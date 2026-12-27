import { createRouter } from '@tanstack/react-router'
import { createIsomorphicFn } from '@tanstack/react-start'
import { getRequestHeader } from '@tanstack/react-start/server'
import { MAIN_CONTENT_ID, mainScrollContainer } from './components/main-content'
import { endFirstLoad, PendingSurface } from './components/pending-surface'
import { handOverPageResources, receivePageResources, type HandedOverResources } from './lib/cached-resource'
import { onServer } from './lib/page-state'
import { keepRequestPageFiles, requestPageFiles } from './lib/request-page-files'
import { checkRouteData } from './lib/route-data'
import { routeTree } from './routeTree.gen'
import { CSP_NONCE_HEADER } from './server/security-headers'

const responseScriptNonce = createIsomorphicFn()
  .server(() => getRequestHeader(CSP_NONCE_HEADER))
  .client(() => undefined)

type HandedOverPage = { resources: HandedOverResources; requestPageFiles: string[] }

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
      const scrolledBeforeScripts = renderedEntry === undefined && visitorHasScrolled()
      renderedEntry = entry
      if (scrolledBeforeScripts) letRouterSeeScroll()
      return entering && !scrolledBeforeScripts
    },
    scrollToTopSelectors: [`#${MAIN_CONTENT_ID}`],
    ssr: { nonce: responseScriptNonce() },
    dehydrate: (): HandedOverPage => ({ resources: handOverPageResources(), requestPageFiles: requestPageFiles(router.ssr?.manifest) }),
    hydrate: (page: HandedOverPage) => {
      receivePageResources(page.resources)
      keepRequestPageFiles(page.requestPageFiles)
    },
  })
  const unsubscribe = router.subscribe('onResolved', () => {
    endFirstLoad()
    unsubscribe()
  })
  return router
}

function visitorHasScrolled() {
  return !onServer && (window.scrollY > 0 || (document.getElementById(MAIN_CONTENT_ID)?.scrollTop ?? 0) > 0)
}

function letRouterSeeScroll() {
  for (const target of [document, mainScrollContainer()]) target?.dispatchEvent(new Event('scroll'))
}

declare module '@tanstack/react-router' {
  interface Register {
    router: ReturnType<typeof getRouter>
  }
}
