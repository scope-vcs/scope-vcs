import type { RepoParams } from '@/api/types'
import type { RepoSummaryResponse, ViewId } from '@/api/types.generated'
import { PendingSurface } from '@/components/pending-surface'
import { RelativeTimestamp } from '@/components/timestamp'
import { TextSkeleton } from '@/components/ui/skeleton'
import { useCachedResource } from '@/lib/use-cached-resource'
import { loadRepositoryLatestActivity } from '@/routes/-repo-activity-actions'
import { useAuth } from '@clerk/tanstack-react-start'
import { Link } from '@tanstack/react-router'
import { useCallback } from 'react'
import { cn } from '@/lib/utils'
import { repoResourceScope } from './repo-resource-scope'
import { repositoryActivityIdentity, repositoryActivityResource } from './repository-activity-resource'
import { useViewingAs } from './use-viewing-as'
import { viewingAsSearch } from './viewing-as'

const STRIP = 'flex min-w-0 flex-1 items-center text-xs'

function loadLatestActivity({ owner, repo }: RepoParams, view: ViewId, signal: AbortSignal) {
  return loadRepositoryLatestActivity({ data: { owner, repo, view }, signal })
}

export function preloadLatestActivity(params: RepoParams, repo: RepoSummaryResponse, scope: string, view: ViewId) {
  if (repo.lifecycle_state !== 'Ready') return null
  return repositoryActivityResource.ensure(
    repositoryActivityIdentity(scope, view),
    String(repo.content_version),
    (signal) => loadLatestActivity(params, view, signal),
  )
}

export function RepositoryLatestActivity({ params, repo }: { params: RepoParams; repo: RepoSummaryResponse }) {
  const { isLoaded, userId } = useAuth()
  const ready = repo.lifecycle_state === 'Ready'
  const { reader, view: selectedView } = useViewingAs()
  const identity = ready && isLoaded
    ? repositoryActivityIdentity(repoResourceScope(repo, userId ?? null), selectedView)
    : null
  const load = useCallback(
    (signal: AbortSignal) => loadLatestActivity({ owner: params.owner, repo: params.repo }, selectedView, signal),
    [params.owner, params.repo, selectedView],
  )
  const current = useCachedResource({
    identity,
    load,
    resource: repositoryActivityResource,
    version: String(repo.content_version),
    fallbackError: 'Latest change unavailable.',
  })

  if (!ready) return null
  if (current.status === 'loading' || current.status === 'idle') {
    return <RepositoryLatestActivityPending onRetry={current.retry} />
  }
  if (current.status === 'failed') {
    return (
      <div className={cn(STRIP, 'gap-3 text-muted-foreground')} data-repo-activity>
        <output>Latest change unavailable.</output>
        <button className="rounded underline underline-offset-4 focus-visible:outline-2 focus-visible:outline-ring" onClick={current.retry} type="button">
          Retry latest change
        </button>
      </div>
    )
  }
  const { entry, head_oid: headOid } = current.value
  if (!entry) {
    return (
      <div className={cn(STRIP, 'text-muted-foreground')} data-repo-activity>
        <p>No changes visible in this view.</p>
      </div>
    )
  }
  const [firstLine = ''] = entry.message.split('\n', 1)
  const message = firstLine === '' ? 'Repository updated' : firstLine
  return (
    <div
      aria-label="Latest repository change"
      data-repo-activity
      className={cn(STRIP, 'flex-wrap gap-x-3 gap-y-0.5 lg:flex-nowrap')}
    >
      <Link
        className="min-w-0 basis-full truncate rounded text-[13px] font-medium hover:underline focus-visible:outline-2 focus-visible:outline-ring lg:flex-1"
        params={{ ...params, entryId: entry.source_id }}
        search={viewingAsSearch(selectedView, reader)}
        title={message}
        to="/$owner/$repo/updates/$entryId"
      >
        {message}
      </Link>
      {current.error && (
        <button
          className="order-last basis-full rounded text-left text-warning-strong underline underline-offset-4 focus-visible:outline-2 focus-visible:outline-ring lg:order-none lg:basis-auto lg:shrink-0"
          onClick={current.retry}
          title="Could not refresh latest change."
          type="button"
        >
          Refresh failed. Retry
        </button>
      )}
      <div className="flex min-w-0 flex-1 items-center gap-x-2 whitespace-nowrap text-muted-foreground lg:flex-none lg:gap-x-3">
        {entry.author && <span className="min-w-0 max-w-28 truncate" title={entry.author}>{entry.author}</span>}
        {entry.occurred_at_unix !== null && <RelativeTimestamp className="shrink-0" value={entry.occurred_at_unix} />}
        {headOid && (
          <span className="shrink-0 font-mono text-xs" title={`Current revision: ${headOid}`}>
            <span className="sr-only">Current revision </span>{headOid.slice(0, 7)}
          </span>
        )}
      </div>
    </div>
  )
}

export function RepositoryLatestActivityPending({ onRetry }: { onRetry?: () => void }) {
  return (
    <div className={STRIP} data-repo-activity>
      <PendingSurface label="Loading latest repository change" onRetry={onRetry}>
        <div className="flex flex-wrap items-center gap-x-3 gap-y-0.5 lg:flex-nowrap">
          <span className="flex h-5 min-w-0 basis-full items-center lg:flex-1">
            <TextSkeleton length="long" size="meta" />
          </span>
          <span className="flex h-4 items-center">
            <TextSkeleton length="medium" size="meta" />
          </span>
        </div>
      </PendingSurface>
    </div>
  )
}
