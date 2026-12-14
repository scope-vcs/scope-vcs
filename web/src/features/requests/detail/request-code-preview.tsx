import type { RepoParams } from '@/api/types'
import type { RequestStateResponse } from '@/api/types.generated'
import { BlockSkeleton } from '@/components/ui/skeleton'
import { useRepoViews } from '@/features/repo-detail/repo-layout-context'
import { affectsRequestKey, createRepoResource, repoResourceKey } from '@/features/repo-detail/repo-resource'
import { useViewingAs } from '@/features/repo-detail/use-viewing-as'
import { displayRouteFilePath } from '@/lib/route-file'
import { useCachedResource } from '@/lib/use-cached-resource'
import { cn } from '@/lib/utils'
import { loadPreviewLines, loadPreviewRevisions } from '@/routes/-request-code-preview'
import { Link, useParams } from '@tanstack/react-router'
import { FileCode2 } from 'lucide-react'
import { useCallback } from 'react'
import { requestChangesResource, requestChangesSelectionIdentity } from '../changes/request-changes-resource'
import { requestPreviewFile } from './request-code-preview-model'

const previewResource = createRepoResource<Awaited<ReturnType<typeof loadPreviewLines>>['lines']>({
  invalidatedBy: ['requestTimeline'],
  affectedBy: affectsRequestKey,
  maxEntries: 32,
})

export function RequestCodePreview({ params, scope, state, viewerId }: {
  params: RepoParams
  scope: string
  state: RequestStateResponse
  viewerId: string | null
}) {
  const { request } = state.detail
  const selectedId = useParams({ strict: false, select: (route) => route.requestId })
  const { view } = useViewingAs()
  const views = useRepoViews()
  const { owner, repo } = params
  const { id, change } = request
  const revision = selectedId === id && request.permissions.can_read_change && change &&
    state.auto_merge.request_id === id && state.auto_merge.head_oid === change.head_oid
    ? state.auto_merge.revision_id : null
  const base = change?.base.kind === 'main' ? change.base.review_base_oid : change?.base.head_oid
  const load = useCallback(async (signal: AbortSignal) => {
    const loaded = await loadPreviewRevisions({
      data: { owner, repo, request_id: id, comparison: 'request', revision_id: revision ?? undefined },
      signal,
    })
    if (loaded.viewerId !== viewerId) throw new Error('The account changed while loading this request.')
    return loaded.revisions
  }, [owner, repo, id, revision, viewerId])
  const revisions = useCachedResource({
    identity: revision ? requestChangesSelectionIdentity(scope, id, revision) : null,
    resource: requestChangesResource,
    fallbackError: 'Request changes are unavailable.',
    load,
  })
  const file = revision && change && base && revisions.value && !revisions.error
    ? requestPreviewFile(revisions.value, revision, change.head_oid, base, views.zonesOf(view))
    : null
  const path = file && displayRouteFilePath(file.path)
  const hasTextChanges = file?.lines.kind === 'text' && file.lines.additions + file.lines.deletions > 0
  const loadLines = useCallback(async (signal: AbortSignal) => {
    if (!revision || !path) throw new Error('No file selected.')
    const loaded = await loadPreviewLines({
      data: { owner, repo, request_id: id, comparison: 'request', revision_id: revision, path: '/' + path, budget: 'standard' },
      signal,
    })
    if (loaded.viewerId !== viewerId) throw new Error('The account changed while loading this request.')
    return loaded.lines
  }, [owner, repo, id, revision, path, viewerId])
  const preview = useCachedResource({
    identity: hasTextChanges && revision && base && change
      ? repoResourceKey(scope, id, view, revision, base, change.head_oid, file.path) : null,
    resource: previewResource,
    fallbackError: 'Preview unavailable.',
    load: loadLines,
  })
  if (!revision) return null
  if (revisions.status === 'loading' || preview.status === 'loading') return <BlockSkeleton className="mt-4 h-36 rounded-lg" />
  if (!file || !path) return null

  const removed = file.kind === 'Deleted'
  const name = file.old_path ? `${displayRouteFilePath(file.old_path)} → ${path}` : path
  const lines = preview.error ? null : preview.value
  return (
    <section aria-label="Code preview" className="mt-4 min-w-0 overflow-hidden rounded-lg bg-secondary text-xs dark:bg-black/30">
      <div className="flex min-h-10 items-center gap-2 bg-card px-3.5">
        <FileCode2 aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
        <Link
          aria-label={`Full diff for ${name}`}
          className="flex min-w-0 flex-1 items-center gap-2 rounded py-2 hover:underline focus-visible:outline-2 focus-visible:outline-ring"
          params={{ ...params, requestId: id }}
          search={(current) => ({ view: current.view, comparison: 'request', revision, path: '/' + path })}
          title={`Full diff for ${name}`}
          to="/$owner/$repo/requests/$requestId/changes"
        >
          <span className="line-clamp-2 font-mono text-[13px] [overflow-wrap:anywhere]">{name}</span>
          {removed && <span className="ml-auto shrink-0 text-muted-foreground">Full diff</span>}
        </Link>
        {!removed && (
          <Link
            className="shrink-0 rounded py-2 font-medium text-muted-foreground hover:text-foreground hover:underline focus-visible:outline-2 focus-visible:outline-ring"
            params={params}
            search={(current) => ({ view: current.view, request: id, file: path })}
            to="/$owner/$repo/code"
          >
            Full file
          </Link>
        )}
      </div>
      {lines?.length ? (
        <div className="grid grid-cols-[max-content_minmax(0,1fr)] gap-x-2 py-2.5 font-mono text-[13px] leading-5 max-sm:text-xs max-sm:leading-5">
          {lines.map((line) => (
            <div
              className={cn(
                'col-span-full grid grid-cols-subgrid px-3.5 py-[3.5px] max-sm:py-0.5',
                line.change === 'added' && 'bg-success-soft text-success-strong',
                line.change === 'removed' && 'bg-danger-soft text-danger-strong',
              )}
              key={line.number}
            >
              <span className="min-w-[2ch] text-right text-muted-foreground select-none">{line.number}</span>
              <code className="whitespace-pre-wrap [overflow-wrap:anywhere] [tab-size:2]">
                {line.change && <span className="sr-only">{line.change} </span>}{line.text}
              </code>
            </div>
          ))}
        </div>
      ) : (
        <p className="px-3.5 py-3 text-muted-foreground">
          {file.lines.kind === 'binary' ? 'Binary file' : hasTextChanges ? 'Preview unavailable' : 'No text changes'}
        </p>
      )}
    </section>
  )
}
