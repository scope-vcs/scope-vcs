import type { RepoParams } from '@/api/types'
import { Appearance } from '@/features/appearance/appearance'
import { preloadThemeLayers } from '@/features/appearance/theme-resource'
import { useAuth } from '@clerk/tanstack-react-start'
import { RedrawGuard } from '@/components/redraw-guard'
import { RepoShell } from '@/components/repo-shell'
import { RepositoryRoutePending } from '@/components/repository-route-pending'
import { RepositoryHtmlPreviewProvider } from '@/components/repository-html-preview-store'
import { RouteErrorPage } from '@/components/route-error-page'
import { RouteNotFoundPage } from '@/components/route-not-found-page'
import { RepoLayoutProvider } from '@/features/repo-detail/repo-layout-context'
import { loadRepoRouteContext } from '@/features/repo-detail/repo-route-context'
import { startRepoServerRender } from '@/features/repo-detail/repo-server-render'
import { useRepoLiveRefresh } from '@/features/repo-detail/repo-live-refresh'
import { loadRepoSummary, repoSummaryIdentity } from '@/features/repo-detail/repo-summary-resource'
import { useRepoReturn } from '@/features/repo-detail/use-repo-return'
import { useRepoSummary } from '@/features/repo-detail/use-repo-summary'
import { parseViewingAsSearch } from '@/features/repo-detail/viewing-as'
import { loadsForServerRender, RouteData, settleRouteData } from '@/lib/route-data'
import { getCurrentViewerId } from '@/lib/viewer-state'
import { loadRepoSummaryState } from '@/routes/-repo-summary-actions'
import {
  Outlet,
  createFileRoute,
  retainSearchParams,
  useRouter,
} from '@tanstack/react-router'
import { useCallback } from 'react'

export const Route = createFileRoute('/$owner/$repo')({
  validateSearch: parseViewingAsSearch,
  search: { middlewares: [retainSearchParams(['view'])] },
  ssr: async ({ params }) => params.status === 'success'
    && await startRepoServerRender()
    && await loadsForServerRender(async () => {
      const live = await loadLive(params.value)
      void preloadThemeLayers(live.repo, getCurrentViewerId() ?? null)
    }),
  loader: async ({ params }) => {
    const live = await loadLive(params)
    const context = await loadRepoRouteContext(params, undefined)
    if (!context) return { live, routeData: null }
    const routeData = await settleRouteData(context, [preloadThemeLayers(context.live.repo, context.viewerId)])
    return { live: context.live, routeData }
  },
  headers: ({ match }) => match.ssr === false ? undefined : { 'cache-control': 'private, no-cache' },
  errorComponent: RepoLayoutError,
  notFoundComponent: RepoNotFound,
  pendingComponent: RepositoryRoutePending,
  component: RepoLayoutRoute,
})

function loadLive(params: RepoParams) {
  return loadRepoSummary(repoSummaryIdentity(params), (signal) => loadRepoSummaryState(params, signal))
}

function RepoLayoutError({ error }: { error: unknown }) {
  const { owner, repo } = Route.useParams()
  const router = useRouter()
  useRepoReturn({
    error,
    identity: repoSummaryIdentity({ owner, repo }),
    load: useCallback((signal: AbortSignal) => loadRepoSummaryState({ owner, repo }, signal), [owner, repo]),
    onAnswer: useCallback(() => void router.invalidate(), [router]),
  })
  return (
    <RouteErrorPage
      error={error}
      fallbackMessage="Unexpected repository error"
      title="Repository unavailable"
    />
  )
}

function RepoNotFound() {
  return (
    <>
      <RedrawGuard />
      <RouteNotFoundPage />
    </>
  )
}

function RepoLayoutRoute() {
  const { userId } = useAuth()
  const params = Route.useParams()
  const { owner, repo } = params
  const router = useRouter()
  const identity = repoSummaryIdentity({ owner, repo })
  const { live: loaded, routeData } = Route.useLoaderData()
  const live = useRepoSummary({
    identity,
    load: useCallback((signal: AbortSignal) => loadRepoSummaryState({ owner, repo }, signal), [owner, repo]),
    onRejected: useCallback(() => void router.invalidate({ forcePending: true }), [router]),
  }) ?? loaded
  const subscribe = useRepoLiveRefresh(live)
  return (
    <RouteData loaded={routeData}>
      <RedrawGuard />
      <RepoLayoutProvider live={live} subscribe={subscribe} summaryIdentity={identity}>
        <Appearance key={JSON.stringify([live.repo.id, userId])} repo={live.repo}>
          <RouteData loaded={null}>
            <RepositoryHtmlPreviewProvider>
              <RepoShell params={params} repo={live.repo}>
                <Outlet />
              </RepoShell>
            </RepositoryHtmlPreviewProvider>
          </RouteData>
        </Appearance>
      </RepoLayoutProvider>
    </RouteData>
  )
}
