import {
  parseLoadDiscussionsInput,
  parseCreateDiscussionInput,
} from '@/api/request-inputs'
import {
  createRequestDiscussionForRequest,
  loadRequestDiscussionsForRequest,
} from '@/features/requests/discussion/request-discussion-api'
import { RequestDiscussionPageBoundary } from '@/features/requests/discussion/request-discussion-page-boundary'
import type { RequestDiscussionActions } from '@/features/requests/discussion/request-discussion-store'
import { RequestDiscussionView } from '@/features/requests/discussion/request-discussion-view'
import { RequestDiscussionPending } from '@/features/requests/detail/request-page-pending'
import { useRepoLayout } from '@/features/repo-detail/repo-layout-context'
import { createFileRoute, getRouteApi } from '@tanstack/react-router'
import { createServerFn } from '@tanstack/react-start'
import { useRequestState } from '@/features/requests/detail/request-state-context'
import { loadRequestDiscussionChanges, loadRequestDiscussionPage, markDiscussionRead } from '@/routes/-request-discussion-actions'
import { MessageSquare } from 'lucide-react'

const discussionRoute = getRouteApi('/$owner/$repo/requests/$requestId')

const loadDiscussions = createServerFn({ method: 'GET' })
  .validator(parseLoadDiscussionsInput)
  .handler(({ data }) => loadRequestDiscussionsForRequest(data))

const createDiscussion = createServerFn({ method: 'POST' })
  .validator(parseCreateDiscussionInput)
  .handler(({ data }) => createRequestDiscussionForRequest(data))

const discussionActions: RequestDiscussionActions = {
  create: (data) => createDiscussion({ data }),
  load: (data) => loadDiscussions({ data }),
  loadFirstPage: (data) => loadRequestDiscussionPage({ data }),
  loadChanges: (data) => loadRequestDiscussionChanges({ data }),
  markRead: (data) => markDiscussionRead({ data }),
}

export const Route = createFileRoute('/$owner/$repo/requests/$requestId/_discussion/')({
  pendingComponent: RequestDiscussionPending,
  component: RequestDiscussionRoute,
})

function RequestDiscussionRoute() {
  const page = useRequestState()
  const { discussionAvailable, scope } = discussionRoute.useLoaderData()
  const params = Route.useParams()
  const search = Route.useSearch()
  const live = useRepoLayout()

  if (!page.state || discussionAvailable === undefined) return null
  const detail = page.state.detail
  const viewer = page.state.viewer
  if (scope !== page.scope) return <RequestDiscussionPending />
  const unavailable = (
    <section className="px-(--app-inset) py-14 text-center">
      <MessageSquare className="mx-auto size-5 text-muted-foreground" />
      <h2 className="mt-3 text-sm font-semibold">Discussion is unavailable</h2>
      <p className="mx-auto mt-1 max-w-md text-sm leading-6 text-muted-foreground">
        The request is still available. Reload the page to try loading its discussion again.
      </p>
    </section>
  )
  const renderDiscussion = (available: boolean) => !available ? unavailable : (
    <RequestDiscussionView
      viewer={viewer}
      viewerId={page.viewerId}
      actions={discussionActions}
      detail={detail}
      focusedDiscussionId={search.discussion}
      live={live}
      params={{ owner: params.owner, repo: params.repo }}
      pending={<RequestDiscussionPending />}
      unavailable={unavailable}
    />
  )
  return (
    <RequestDiscussionPageBoundary available={discussionAvailable} fallback={<RequestDiscussionPending />}>
      {renderDiscussion}
    </RequestDiscussionPageBoundary>
  )
}
