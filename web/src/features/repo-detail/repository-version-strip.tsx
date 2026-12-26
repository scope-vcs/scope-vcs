import type { RepoParams } from '@/api/types'
import type { RepoSummaryResponse, ViewId } from '@/api/types.generated'
import { DiffStatSummary } from '@/components/diff-stat'
import { RelativeTimestamp } from '@/components/timestamp'
import { Badge } from '@/components/ui/badge'
import { historyEntryCacheKey, historyEntryResource } from '@/features/history/history-resource-cache'
import { loadRequestStateValue, reloadRequestStateValue, requestStateIdentity, requestStateResource } from '@/features/requests/detail/request-state-resource'
import { requestMergeabilityLabel, requestMergeabilityTone } from '@/features/requests/detail/request-labels'
import { diffStatWithChanges } from '@/lib/diff-stat'
import { selectedRouteFilePath } from '@/lib/route-file'
import { useCachedResource } from '@/lib/use-cached-resource'
import { cn } from '@/lib/utils'
import { loadHistoryEntry } from '@/routes/-repo-history-actions'
import { loadRequestChildrenForViewer, loadRequestStateForViewer } from '@/routes/-request-state-actions'
import { useAuth } from '@clerk/tanstack-react-start'
import { Link } from '@tanstack/react-router'
import { useCallback, type ReactNode } from 'react'
import { repoResourceScope } from './repo-resource-scope'
import type { RepositoryVersion } from './repository-version'
import { useViewingAs } from './use-viewing-as'
import { viewingAsSearch } from './viewing-as'
import { useRepoScope } from './repo-layout-context'

const STRIP = 'flex min-w-0 flex-1 flex-wrap items-center gap-x-3 gap-y-1 text-xs'
const LINK = 'shrink-0 rounded font-medium underline underline-offset-4 focus-visible:outline-2 focus-visible:outline-ring'

function requestStripLoads(params: RepoParams, requestId: string, viewerId: string | null) {
  const request = { ...params, request_id: requestId }
  return {
    state: (signal: AbortSignal, held?: number) => loadRequestStateForViewer(request, viewerId, signal, held),
    children: (cursor: string, signal: AbortSignal) => loadRequestChildrenForViewer({ ...request, cursor }, viewerId, signal),
  }
}

async function loadUpdateEntry({ owner, repo }: RepoParams, entryId: string, view: ViewId, signal: AbortSignal) {
  const { entry } = await loadHistoryEntry({ data: { entry: entryId, owner, repo, view }, signal })
  return entry
}

export function preloadVersionStrip(params: RepoParams, version: RepositoryVersion, scope: string, view: ViewId, viewerId: string | null) {
  if (version.kind === 'request') {
    const { state, children } = requestStripLoads(params, version.id, viewerId)
    return loadRequestStateValue(requestStateIdentity(scope, version.id), state, children).catch(() => null)
  }
  if (version.kind === 'update') {
    return historyEntryResource.ensure(
      historyEntryCacheKey({ entry: version.id, scope, view }),
      '',
      (signal) => loadUpdateEntry(params, version.id, view, signal),
    )
  }
  return null
}

export function RepositoryRequestStrip({
  params,
  repo,
  requestId,
}: {
  params: RepoParams
  repo: RepoSummaryResponse
  requestId: string
}) {
  const { isLoaded, userId } = useAuth()
  const viewerId = userId ?? null
  const scope = isLoaded ? repoResourceScope(repo, viewerId) : null
  const identity = scope ? requestStateIdentity(scope, requestId) : null
  const load = useCallback((signal: AbortSignal) => {
    if (identity === null) throw new Error('Request state scope is unavailable.')
    const { state, children } = requestStripLoads(params, requestId, viewerId)
    return reloadRequestStateValue(identity, state, children, signal)
  }, [identity, params, requestId, viewerId])
  const current = useCachedResource({
    fallbackError: 'Request details are unavailable.',
    identity,
    load,
    resource: requestStateResource,
  })
  const detail = current.value?.state?.detail
  const changes = diffStatWithChanges(detail?.diff_stat ?? null)
  return (
    <VersionStrip
      className="text-info-strong"
      title={detail?.request.title ?? 'Request'}
    >
      {detail && (
        <>
          <Badge variant={requestMergeabilityTone(detail.request)}>{requestMergeabilityLabel(detail.request)}</Badge>
          {changes && <DiffStatSummary detail="exact" stat={changes} />}
          {detail.request.change ? (
            <span className="font-mono" title={detail.request.change.head_oid}>{detail.request.change.head_oid.slice(0, 7)}</span>
          ) : null}
        </>
      )}
      <Link className={LINK} params={{ ...params, requestId }} search={{}} to="/$owner/$repo/requests/$requestId">
        Open request
      </Link>
    </VersionStrip>
  )
}

export function RepositoryUpdateStrip({
  entryId,
  params,
  repo,
  selectedPath,
}: {
  entryId: string
  params: RepoParams
  repo: RepoSummaryResponse
  selectedPath: string | null
}) {
  const { reader, view } = useViewingAs()
  const scope = useRepoScope(repo)
  const load = useCallback(
    (signal: AbortSignal) => loadUpdateEntry({ owner: params.owner, repo: params.repo }, entryId, view, signal),
    [entryId, params.owner, params.repo, view],
  )
  const current = useCachedResource({
    fallbackError: 'Update details are unavailable.',
    identity: scope ? historyEntryCacheKey({ entry: entryId, scope, view }) : null,
    load,
    resource: historyEntryResource,
  })
  const entry = current.value
  const changedPath = selectedRouteFilePath(entry?.files ?? [], selectedPath ?? undefined)
  return (
    <VersionStrip
      className="text-warning-strong"
      title={pastUpdateTitle(entry?.message ?? '')}
    >
      {entry?.author && <span className="min-w-0 max-w-40 truncate">{entry.author}</span>}
      {entry && entry.occurred_at_unix !== null && <RelativeTimestamp className="shrink-0" value={entry.occurred_at_unix} />}
      <Link
        className={LINK}
        params={{ ...params, entryId }}
        search={{ ...viewingAsSearch(view, reader), path: changedPath ?? undefined }}
        to="/$owner/$repo/updates/$entryId"
      >
        View changes
      </Link>
      <Link
        className={LINK}
        params={params}
        search={{ file: selectedPath ?? undefined }}
        to="/$owner/$repo/code"
      >
        Back to latest
      </Link>
    </VersionStrip>
  )
}

function VersionStrip({
  children,
  className,
  title,
}: {
  children: ReactNode
  className: string
  title: string
}) {
  return (
    <div className={cn(STRIP, className)} data-repo-activity>
      <p className="min-w-0 basis-full truncate text-[13px] font-medium text-foreground lg:flex-[1_1_9rem]" title={title}>
        {title}
      </p>
      {children}
    </div>
  )
}

function pastUpdateTitle(message: string) {
  const [firstLine = ''] = message.split('\n', 1)
  return firstLine === '' ? 'Past update' : firstLine
}
