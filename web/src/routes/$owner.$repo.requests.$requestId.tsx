import { EmptyState } from '@/components/empty-state'
import { Button } from '@/components/ui/button'
import { ChildRoutesPending } from '@/components/child-routes-pending'
import { RequestUnavailablePage } from '@/features/requests/detail/request-detail-page'
import { RequestDetailPagePending } from '@/features/requests/detail/request-page-pending'
import { RequestStateProvider, useRequestState } from '@/features/requests/detail/request-state-context'
import { requestParamsForRoute } from '@/features/requests/detail/request-route-data'
import { loadRequestStateValue, requestStateIdentity } from '@/features/requests/detail/request-state-resource'
import {
  requestAttachmentResourceIdentity,
  warmRequestAttachments,
} from '@/features/requests/attachments/request-attachment-resource'
import { loadRepoSummary, repoSummaryIdentity, retainedRepoSummary } from '@/features/repo-detail/repo-summary-resource'
import { repoChangeGeneration } from '@/features/repo-detail/repo-resource'
import { repoResourceScope } from '@/features/repo-detail/repo-resource-scope'
import type { RequestParams } from '@/api/types'
import { prepareMarkdown } from '@/features/markdown/markdown-drawing-resource'
import { onServer } from '@/lib/page-state'
import { loadsForServerRender } from '@/lib/route-data'
import { getCurrentViewerId } from '@/lib/viewer-state'
import { loadRequestAttachmentsForViewer } from '@/routes/-request-attachment-actions'
import {
  loadRequestChildrenForViewer,
  loadRequestState,
  loadRequestStateForViewer,
  requestStateForViewer,
} from '@/routes/-request-state-actions'
import { startRequestChanges } from '@/routes/-request-changes-start'
import { loadRequestDiscussionFirstPage, loadRequestDiscussionRoute } from '@/routes/-request-discussion-loader'
import { loadRepoSummaryState } from '@/routes/-repo-summary-actions'
import { createFileRoute, Outlet } from '@tanstack/react-router'
import { useMemo } from 'react'

type RequestRouteParams = Parameters<typeof requestParamsForRoute>[0]

export const Route = createFileRoute('/$owner/$repo/requests/$requestId')({
  validateSearch: (search: Record<string, unknown>): { discussion?: string; stack?: boolean; preview?: string } => ({
    preview: search.preview === 'presentation' ? search.preview : undefined,
    stack: typeof search.stack === 'boolean' ? search.stack : undefined,
    discussion: typeof search.discussion === 'string' && search.discussion.trim()
      ? search.discussion.trim()
      : undefined,
  }),
  loaderDeps: ({ search }) => ({ discussion: search.discussion }),
  ssr: ({ location, params, search }) => params.status === 'success' && search.status === 'success'
    && loadsForServerRender(() => loadRequestPage(params.value, search.value.discussion, location)),
  loader: ({ deps, params, location }) => loadRequestPage(params, deps.discussion, location),
  pendingComponent: RequestRoutePending,
  component: RequestRoute,
})

async function loadRequestPage(params: RequestRouteParams, discussionId: string | undefined, { pathname, search }: { pathname: string; search: Record<string, unknown> }) {
  const data = requestParamsForRoute(params)
  const repoParams = { owner: params.owner, repo: params.repo }
  const summaryIdentity = repoSummaryIdentity(repoParams)
  const showsDiscussion = !pathname.endsWith('/changes')
  const activeViewerId = getCurrentViewerId()
  const generation = repoChangeGeneration()
  const unchanged = () => repoChangeGeneration() === generation
  const started = retainedRepoSummary(summaryIdentity) === null
    ? startRequestPageLoads(data, showsDiscussion, discussionId)
    : null
  const live = await loadRepoSummary(summaryIdentity, (signal) => loadRepoSummaryState(repoParams, signal))
  const answered = activeViewerId === undefined ? await (started?.state ?? loadRequestState({ data })) : null
  const viewerId = answered ? answered.viewerId : activeViewerId ?? null
  const scope = repoResourceScope(live.repo, viewerId)
  if (!showsDiscussion) startRequestChanges(data, scope, search)
  const attachments = !started || unchanged()
    ? warmRequestAttachments(requestAttachmentResourceIdentity(scope, data.request_id), async (signal) => {
        const loaded = await (started?.attachments ?? loadRequestAttachmentsForViewer({ data, signal }))
        if (loaded.viewerId !== viewerId) throw new Error('The account changed while loading attachments.')
        return { attachments: loaded.attachments, limits: loaded.limits, mediaCacheKey: loaded.mediaCacheKey }
      })
    : null
  const discussionAvailable = showsDiscussion
    ? loadRequestDiscussionRoute(data, scope, viewerId, discussionId, unchanged() ? started?.discussion : undefined)
    : undefined
  const loaded = await loadRequestStateValue(
    requestStateIdentity(scope, data.request_id),
    answered && unchanged()
      ? () => Promise.resolve({ state: answered.state, presentation: answered.presentation })
      : started && unchanged()
        ? () => requestStateForViewer(started.state, viewerId)
        : (signal, held) => loadRequestStateForViewer(data, viewerId, signal, held),
    (cursor, signal) => loadRequestChildrenForViewer({ ...data, cursor }, viewerId, signal),
  )
  const request = showsDiscussion ? loaded?.state?.detail.request : undefined
  if (request) {
    const texts = [request.description_markdown, request.ask?.text_markdown ?? '']
    await prepareMarkdown(texts.map((source) => ({ source })))
  }
  if (onServer) {
    await attachments
    if (await discussionAvailable === false && loaded?.state) throw new Error('Discussion is unavailable.')
  }
  return { scope, viewerId, showsDiscussion }
}

function startRequestPageLoads(data: RequestParams, showsDiscussion: boolean, discussionId: string | undefined) {
  const started = {
    state: loadRequestState({ data }),
    attachments: loadRequestAttachmentsForViewer({ data }),
    discussion: showsDiscussion ? loadRequestDiscussionFirstPage(data, discussionId) : undefined,
  }
  void started.state.catch(() => {})
  void started.attachments.catch(() => {})
  void started.discussion?.catch(() => {})
  return started
}

function RequestRoutePending() {
  return <ChildRoutesPending below="/$owner/$repo/requests/$requestId" />
}

function RequestRoute() {
  const params = Route.useParams()
  const page = Route.useLoaderData()
  const requestParams = useMemo(() => requestParamsForRoute({
    owner: params.owner,
    repo: params.repo,
    requestId: params.requestId,
  }), [params.owner, params.repo, params.requestId])
  return (
    <RequestStateProvider loadedViewerId={page.viewerId} params={requestParams}>
      <RequestRouteContent params={{ owner: params.owner, repo: params.repo }} />
    </RequestStateProvider>
  )
}

function RequestRouteContent({ params }: { params: { owner: string; repo: string } }) {
  const page = useRequestState()
  if (page.unavailable) return <RequestUnavailablePage params={params} />
  if (!page.state && page.error) return (
    <EmptyState title="Request unavailable" description={page.error} action={<Button onClick={page.retry} variant="secondary">Try again</Button>} />
  )
  if (!page.state) return <RequestDetailPagePending />
  return <Outlet />
}
