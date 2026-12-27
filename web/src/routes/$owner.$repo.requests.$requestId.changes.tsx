import { reviewRevisionFor, ReviewCheckpoint } from '@/features/requests/changes/request-review-checkpoint'
import {
  parseLoadRequestRevisionsInput,
  parseLoadRequestRevisionDiffInput,
  parseLoadDiscussionsInput,
  parseCreateDiscussionInput,
} from '@/api/request-inputs'
import {
  type LoadRequestRevisionDiffInput,
  loadRequestRevisionFileDiffForRequest,
  loadRequestRevisionsForRequest,
} from '@/api/requests'
import { EmptyState } from '@/components/empty-state'
import { Button } from '@/components/ui/button'
import {
  type CreateDiscussionInput,
  type LoadDiscussionsInput,
  createRequestDiscussionForRequest,
  loadRequestDiscussionsForRequest,
} from '@/features/requests/discussion/request-discussion-api'
import { RequestAttachmentProvider } from '@/features/requests/attachments/request-attachment-context'
import { requestAttachmentActions } from '@/routes/-request-attachment-actions'
import { loadDiscussionReferencePage } from '@/features/requests/changes/request-changes-discussion-references'
import { keepUnchangedRevisions, requestChangesResource, requestChangesSelectionIdentity, requestChangesQuery, retainPinnedRequestChanges, warmRequestChanges } from '@/features/requests/changes/request-changes-resource'
import { loadRequestChangesFirstPage } from '@/features/requests/changes/request-changes-first-page'
import { useCachedResource } from '@/lib/use-cached-resource'
import { parseRequestChangesSearch } from '@/features/requests/changes/request-changes-search'
import { RequestChangesWorkbench } from '@/features/requests/changes/request-changes-workbench'
import { RequestChangesBodyPending } from '@/features/requests/changes/request-changes-body-pending'
import { RequestChangesPending } from '@/features/requests/detail/request-page-pending'
import { RequestChangesScreen } from '@/features/requests/changes/request-changes-screen'
import {
  requestChangeSelection,
  requestRevisionPin,
} from '@/features/requests/changes/request-changes-model'
import { useRequestState } from '@/features/requests/detail/request-state-context'
import { requestParamsForRoute } from '@/features/requests/detail/request-route-data'
import { useRepoLayout } from '@/features/repo-detail/repo-layout-context'
import { repoResourceScope } from '@/features/repo-detail/repo-resource-scope'
import { repoTimelineGeneration } from '@/features/repo-detail/repo-resource'
import { repoSummaryIdentity, retainedRepoSummary } from '@/features/repo-detail/repo-summary-resource'
import { requestStateIdentity, requestStateResource } from '@/features/requests/detail/request-state-resource'
import { onServer } from '@/lib/page-state'
import { routeDataDeadline, settlesBy } from '@/lib/route-data'
import { getCurrentViewerId } from '@/lib/viewer-state'
import { Link, createFileRoute } from '@tanstack/react-router'
import { auth } from '@clerk/tanstack-react-start/server'
import { createServerFn } from '@tanstack/react-start'
import { getRequest } from '@tanstack/react-start/server'
import { GitCommit } from 'lucide-react'
import { useAuth } from '@clerk/tanstack-react-start'
import { useCallback, useEffect, useMemo } from 'react'

const loadRevisionDiff = createServerFn({ method: 'GET' })
  .validator(parseLoadRequestRevisionDiffInput)
  .handler(({ data }) => loadRequestRevisionFileDiffForRequest(data, getRequest().signal))

const loadRevisions = createServerFn({ method: 'GET' })
  .validator(parseLoadRequestRevisionsInput)
  .handler(async ({ data }) => {
    const [{ userId }, revisions] = await Promise.all([
      auth(),
      loadRequestRevisionsForRequest(data),
    ])
    return { revisions, viewerId: userId }
  })

const loadDiscussions = createServerFn({ method: 'GET' })
  .validator(parseLoadDiscussionsInput)
  .handler(({ data }) => loadDiscussionReferencePage(data, loadRequestDiscussionsForRequest))

const createDiscussion = createServerFn({ method: 'POST' })
  .validator(parseCreateDiscussionInput)
  .handler(({ data }) => createRequestDiscussionForRequest(data))

const createDiscussionForView = (data: CreateDiscussionInput) =>
  createDiscussion({ data })

const loadDiffForView = (
  data: LoadRequestRevisionDiffInput,
  signal?: AbortSignal,
) => loadRevisionDiff({ data, signal })
const loadDiscussionsForView = (data: LoadDiscussionsInput) =>
  loadDiscussions({ data })

export const Route = createFileRoute(
  '/$owner/$repo/requests/$requestId/changes',
)({
  validateSearch: parseRequestChangesSearch,
  loaderDeps: ({ search }) => ({ comparison: search.comparison, commit: search.commit, revision: search.revision }),
  loader: ({ abortController, deps, location, params, parentMatchPromise }) => {
    const data = { ...requestParamsForRoute(params), ...requestChangesQuery(deps) }
    const generation = repoTimelineGeneration()
    const summary = retainedRepoSummary(repoSummaryIdentity(params))
    const viewerId = getCurrentViewerId()
    const knownScope = summary && viewerId !== undefined ? repoResourceScope(summary.repo, viewerId) : null
    const awaitsChange = (scope: string) =>
      requestStateResource.peek(requestStateIdentity(scope, params.requestId))?.state?.detail.request.change === null
    if (knownScope !== null && awaitsChange(knownScope)) return
    const warmed = warmRequestChanges({
      identityFor: (scope) => requestChangesSelectionIdentity(scope, params.requestId, deps.revision, deps.commit, deps.comparison),
      knownScope,
      load: (signal) => loadRevisions({ data, signal }),
      resolveTarget: async () => {
        const parent = (await parentMatchPromise).loaderData
        if (!parent?.scope || awaitsChange(parent.scope)) return null
        return { scope: parent.scope, viewerId: parent.viewerId }
      },
      signal: abortController.signal,
      unchanged: () => repoTimelineGeneration() === generation,
    })
    if (!onServer) return
    return settlesBy(routeDataDeadline(), warmed.then(async () => {
      const scope = (await parentMatchPromise).loaderData?.scope
      const repo = retainedRepoSummary(repoSummaryIdentity(params))?.repo
      const revisions = scope && requestChangesResource.peek(requestChangesSelectionIdentity(scope, params.requestId, deps.revision, deps.commit, deps.comparison))
      if (!repo || !revisions) return
      await loadRequestChangesFirstPage({
        loadDiff: loadDiffForView,
        loadDiscussions: loadDiscussionsForView,
        params: requestParamsForRoute(params),
        repo,
        revisions,
        scope,
        search: parseRequestChangesSearch(location.search),
      })
    }))
  },
  pendingComponent: RequestChangesPending,
  component: RequestChangesRoute,
})

function RequestChangesRoute() {
  const page = useRequestState()
  const params = Route.useParams()
  const search = Route.useSearch()
  const navigate = Route.useNavigate()
  const live = useRepoLayout()
  const { owner, repo, requestId } = params
  const requestParams = useMemo(
    () => requestParamsForRoute({ owner, repo, requestId }),
    [owner, repo, requestId],
  )
  const { userId, isLoaded } = useAuth()
  const scope = isLoaded ? repoResourceScope(live.repo, userId ?? null) : null
  const query = useMemo(
    () => requestChangesQuery({ comparison: search.comparison, commit: search.commit, revision: search.revision }),
    [search.comparison, search.commit, search.revision],
  )
  const awaitsChange = page.state?.detail.request.change === null
  const identity = scope && !awaitsChange
    ? requestChangesSelectionIdentity(scope, requestId, query.revision_id, query.commit_oid, query.comparison)
    : null
  const load = useCallback(
    (signal: AbortSignal) => loadRevisions({
      data: {
        ...requestParams,
        ...query,
      },
      signal,
    }).then((loaded) => keepUnchangedRevisions(identity, loaded.revisions)),
    [identity, requestParams, query],
  )
  const resource = useCachedResource({
    fallbackError: 'Request changes are unavailable.',
    identity,
    load,
    resource: requestChangesResource,
  })
  const revisions = resource.value
  const selection = revisions
    ? requestChangeSelection(revisions.revisions, revisions.review_revision_id, search)
    : null
  const pin = useMemo(
    () => requestRevisionPin(selection?.revision ?? null, query.comparison === 'commit' ? selection?.commit ?? null : null, search.revision),
    [search.revision, selection?.commit, selection?.revision, query.comparison],
  )
  useEffect(() => {
    if (!pin || !scope || !revisions || resource.error !== null || resource.refreshing) return
    retainPinnedRequestChanges(scope, requestId, { ...pin, comparison: query.comparison }, revisions)
    void navigate({
      params,
      replace: true,
      resetScroll: false,
      search: (current) => ({ ...current, ...pin }),
      to: '/$owner/$repo/requests/$requestId/changes',
    })
  }, [navigate, params, pin, query.comparison, requestId, resource.error, resource.refreshing, revisions, scope])

  if (!page.state) return null
  const review = reviewRevisionFor(page.state, page.identity, live.repo.access.actor === 'Public')
  const current = review !== null && !resource.error && !resource.refreshing && !page.error &&
    scope === page.scope && !selection?.error && selection?.revision?.id === review.id &&
    selection.revision.new_head_oid === review.head
  if (awaitsChange) {
    return (
      <RequestChangesScreen
        params={params}
        revisions={null}
        selectedRevisionId={null}
        title={page.state.detail.request.title}
      >
        <EmptyState
          action={(
            <Button asChild variant="secondary">
              <Link params={params} to="/$owner/$repo/requests/$requestId">
                Back to discussion
              </Link>
            </Button>
          )}
          description="Changes appear here once someone starts a branch for this request."
          icon={<GitCommit />}
          title="No change yet"
        />
      </RequestChangesScreen>
    )
  }

  return (
    <RequestChangesScreen
      params={params}
      revisions={revisions}
      selectedRevisionId={selection?.revision?.id ?? null}
      title={page.state.detail.request.title}
    >
      {revisions
        ? (
            <RequestAttachmentProvider
              actions={requestAttachmentActions}
              live={live}
              requestId={requestId}
              viewerId={page.viewerId ?? 'anonymous'}
            >
              <RequestChangesWorkbench
                accessScope={scope}
                canCommentOnChange={page.state.detail.request.permissions.can_comment_on_change}
                createDiscussion={createDiscussionForView}
                view={live.repo.access.view}
                loadDiff={loadDiffForView}
                loadDiscussions={loadDiscussionsForView}
                onSearchChange={(nextSearch) => {
                  void navigate({
                    params,
                    replace: true,
                    resetScroll: false,
                    search: (current) => ({ view: current.view, ...nextSearch }),
                    to: '/$owner/$repo/requests/$requestId/changes',
                  })
                }}
                params={requestParams}
                repoId={live.repo.id}
                reviewAction={review ? <ReviewCheckpoint current={current} key={review.storageKey} revision={review} /> : null}
                revisions={revisions}
                search={search}
              />
            </RequestAttachmentProvider>
          )
        : !isLoaded || resource.refreshing
          ? <RequestChangesBodyPending />
          : <RequestChangesUnavailable params={params} resource={resource} />}
    </RequestChangesScreen>
  )
}

function RequestChangesUnavailable({
  params,
  resource,
}: {
  params: { owner: string; repo: string; requestId: string }
  resource: { error: string | null; refreshing: boolean; retry: () => void }
}) {
  const { owner, repo, requestId } = params
  return (
    <EmptyState
      description={resource.error}
      action={
        <div className="flex flex-wrap justify-center gap-3">
          <Button
            disabled={resource.refreshing}
            onClick={resource.retry}
          >
            {resource.refreshing ? 'retrying changes…' : 'retry changes'}
          </Button>
          <Button asChild variant="secondary">
            <Link params={{ owner, repo, requestId }} to="/$owner/$repo/requests/$requestId">
              back to discussion
            </Link>
          </Button>
          <output className="sr-only">{resource.refreshing ? 'loading request changes' : 'changes could not load'}</output>
        </div>
      }
      icon={<GitCommit />}
      title="changes couldn't load"
    />
  )
}
