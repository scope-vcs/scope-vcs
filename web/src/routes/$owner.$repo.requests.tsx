import type { RepoParams } from '@/api/types'
import type { ViewId } from '@/api/types.generated'
import { RepoContentError } from '@/components/repo-content-error'
import { loadRepoRouteContext } from '@/features/repo-detail/repo-route-context'
import { REQUEST_ASKS_SIDEBAR_PAGE_SIZE, REQUEST_ASKS_SIDEBAR_QUERY } from '@/features/requests/backlog/request-backlog-model'
import { requestBacklogIdentity, warmRequestBacklog } from '@/features/requests/backlog/request-backlog-resource'
import { requestQueueIdentity, warmRequestQueue } from '@/features/requests/workspace/request-queue-cache'
import { RequestsPage } from '@/features/requests/workspace/requests-page'
import { RequestsPagePending } from '@/features/requests/workspace/requests-page-pending'
import { RouteData, settleRouteData } from '@/lib/route-data'
import { requestBacklogPageLoader, requestQueueLoaders } from '@/routes/-request-workspace-actions'
import { Outlet, createFileRoute } from '@tanstack/react-router'

export const Route = createFileRoute('/$owner/$repo/requests')({
  loaderDeps: ({ search }) => ({ view: search.view }),
  loader: async ({ deps, params }) => {
    if ('requestId' in params && params.requestId) return null
    return loadRequestsIndex({ owner: params.owner, repo: params.repo }, deps.view).catch(() => null)
  },
  errorComponent: RepoContentError,
  pendingComponent: RequestsPagePending,
  component: RequestsRoute,
})

async function loadRequestsIndex(params: RepoParams, requested: ViewId | undefined) {
  const context = await loadRepoRouteContext(params, requested)
  if (!context) return null
  const { live, scope, view } = context
  const version = String(live.repo.change_version)
  const asks = { ...REQUEST_ASKS_SIDEBAR_QUERY, search: '' }
  return settleRouteData(context, [
    warmRequestQueue(requestQueueIdentity(scope, view), version, requestQueueLoaders(params, view)),
    warmRequestBacklog(
      requestBacklogIdentity(scope, view, asks),
      version,
      requestBacklogPageLoader(params, view, asks, REQUEST_ASKS_SIDEBAR_PAGE_SIZE),
    ),
  ])
}

function RequestsRoute() {
  return (
    <RouteData loaded={Route.useLoaderData()}>
      <RequestsPage params={Route.useParams()}>
        <RouteData loaded={null}><Outlet /></RouteData>
      </RequestsPage>
    </RouteData>
  )
}
