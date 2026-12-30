import { preloadUpdate } from '@/features/history/update-data'
import { UpdatePage } from '@/features/history/update-page'
import { UpdatePagePending } from '@/features/history/update-page-pending'
import { parseUpdateSearch } from '@/features/history/update-search'
import { RouteErrorContent } from '@/components/route-error-page'
import { fillServerRender } from '@/features/repo-detail/repo-route-context'
import { parseViewingAsSearch } from '@/features/repo-detail/viewing-as'
import { createFileRoute } from '@tanstack/react-router'

export const Route = createFileRoute('/$owner/$repo/updates/$entryId')({
  validateSearch: parseUpdateSearch,
  loader: ({ location, params }) => fillServerRender(params, parseViewingAsSearch(location.search).view, (context) => preloadUpdate(params, context)),
  errorComponent: ({ error }) => (
    <RouteErrorContent
      error={error}
      fallbackMessage="Unexpected update error"
      title="Update unavailable"
    />
  ),
  pendingComponent: UpdatePagePending,
  component: UpdateRoute,
})

function UpdateRoute() {
  return (
    <UpdatePage
      params={Route.useParams()}
      search={Route.useSearch()}
    />
  )
}
