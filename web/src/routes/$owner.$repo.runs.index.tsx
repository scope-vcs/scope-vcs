import { fillServerRender } from '@/features/repo-detail/repo-route-context'
import { RepositoryRunsRoute } from '@/features/runs/repository-runs-route'
import { preloadRunsPage } from '@/features/runs/runs-page-data'
import { RunsPagePending } from '@/features/runs/runs-page-pending'
import { RunsPageError } from '@/features/runs/runs-page-error'
import { createFileRoute } from '@tanstack/react-router'

export const Route = createFileRoute('/$owner/$repo/runs/')({
  loader: ({ params }) => fillServerRender(params, undefined, ({ scope }) => preloadRunsPage(params, scope)),
  errorComponent: RunsPageError,
  pendingComponent: RunsPagePending,
  component: RepoRunsRoute,
})

function RepoRunsRoute() {
  return <RepositoryRunsRoute params={Route.useParams()} />
}
