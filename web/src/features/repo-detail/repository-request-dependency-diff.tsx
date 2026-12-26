import type { RepoViews } from '@/api/repo-views'
import type { ReadableRepoSummary, RepoParams } from '@/api/types'
import type {
  RepositoryDependencyFindingResponse,
  RequestSummaryResponse,
  RepositoryRequestDependencyDiffResponse,
} from '@/api/types.generated'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { useCachedResource } from '@/lib/use-cached-resource'
import { cn } from '@/lib/utils'
import { loadRepositoryRequestDependencies } from '@/routes/-repo-dependency-actions'
import { ChevronDown, Network } from 'lucide-react'
import { useCallback, useId, useState } from 'react'
import { useRepoViews } from './repo-layout-context'
import {
  dependencyResourceKey,
  repositoryRequestDependenciesResource,
} from './repository-dependency-map-resources'

const highlightTones = {
  danger: 'text-danger-strong',
  success: 'text-success-strong',
  warning: 'text-warning-strong',
} as const

const FLUSH_LEFT_ICON_VIEW_BOX = '1 0 24 24'

type VisiblePresentation = Exclude<RequestDependencyDiffPresentation, { kind: 'hidden' }>

export type RepositoryRequestDependencyDiffState = {
  open: boolean
  panelId: string
  presentation: VisiblePresentation
  retry: () => void
  toggle: () => void
  views: Pick<RepoViews, 'name' | 'zoneName'>
}

export function useRepositoryRequestDependencyDiff({
  params,
  repo,
  request,
  viewerId,
}: {
  params: RepoParams
  repo: ReadableRepoSummary
  request: RequestSummaryResponse
  viewerId: string | null
}): RepositoryRequestDependencyDiffState | null {
  const [openRequestId, setOpenRequestId] = useState<string | null>(null)
  const panelId = useId()
  const views = useRepoViews()
  const readsFullView = views.full !== null && views.mayRead(repo.access.view, views.full)
  const change = request.permissions.can_read_change ? request.change : null
  const identity = readsFullView && change && repo.lifecycle_state === 'Ready'
    ? dependencyResourceKey(repo, viewerId, 'request', request.id)
    : null
  const { owner, repo: repoName } = params
  const requestId = request.id
  const load = useCallback((signal: AbortSignal) => loadRepositoryRequestDependencies({
    data: { owner, repo: repoName, request_id: requestId },
    signal,
  }), [owner, repoName, requestId])
  const resource = useCachedResource({
    fallbackError: 'Dependency changes unavailable.',
    identity,
    load,
    resource: repositoryRequestDependenciesResource,
    version: change ? `${change.head_oid}:${change.base_version}` : '',
  })
  const toggle = useCallback(() => {
    setOpenRequestId((current) => (current === requestId ? null : requestId))
  }, [requestId])
  if (!identity) return null
  const presentation = requestDependencyDiffPresentation({
    refreshError: resource.error,
    refreshing: resource.refreshing,
    response: resource.value,
  })
  if (presentation.kind === 'hidden') return null
  return {
    open: openRequestId === requestId,
    panelId,
    presentation,
    retry: resource.retry,
    toggle,
    views,
  }
}

export function RepositoryRequestDependencyDiffTrigger({
  diff,
}: {
  diff: RepositoryRequestDependencyDiffState
}) {
  if (diff.presentation.kind === 'failed') {
    return (
      <span className="inline-flex min-w-0 flex-wrap items-center gap-2 text-muted-foreground">
        <Network aria-hidden="true" className="size-3.5 shrink-0" viewBox={FLUSH_LEFT_ICON_VIEW_BOX} />
        <span className="text-danger-strong">{diff.presentation.label}</span>
        <Button className="h-6 px-1.5 text-xs" onClick={diff.retry} size="sm" type="button" variant="ghost">Retry</Button>
      </span>
    )
  }
  return (
    <span className="inline-flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-1">
      <button
        aria-controls={diff.panelId}
        aria-expanded={diff.open}
        className="request-check-toggle"
        onClick={diff.toggle}
        type="button"
      >
        <span aria-hidden="true" className="request-action-icon flex shrink-0 text-muted-foreground">
          <Network className="size-3.5" viewBox={FLUSH_LEFT_ICON_VIEW_BOX} />
        </span>
        <span className="shrink-0">Dependencies</span>
        <ChevronDown aria-hidden="true" />
      </button>
      {diff.presentation.highlights.map((item) => (
        <span className={cn('text-xs', highlightTones[item.tone])} key={item.label}>{item.label}</span>
      ))}
      {diff.presentation.meta && <span className="text-xs text-muted-foreground">{diff.presentation.meta}</span>}
    </span>
  )
}

export function RepositoryRequestDependencyDiffPanel({
  diff,
}: {
  diff: RepositoryRequestDependencyDiffState
}) {
  if (diff.presentation.kind !== 'diff' || !diff.open) return null
  return (
    <div aria-label="Import changes" className="mt-2 max-w-4xl text-xs" id={diff.panelId} role="region">
      {diff.presentation.incomplete && <p className="text-muted-foreground">{diff.presentation.incomplete}</p>}
      <CrossingList crossings={diff.presentation.newCrossings} title="Breaks for some readers" tone="danger" views={diff.views} />
      <CrossingList crossings={diff.presentation.resolvedCrossings} title="No longer broken" tone="success" views={diff.views} />
    </div>
  )
}

function CrossingList({
  crossings,
  title,
  tone,
  views,
}: {
  crossings: RepositoryDependencyFindingResponse[]
  title: string
  tone: 'danger' | 'success'
  views: Pick<RepoViews, 'name' | 'zoneName'>
}) {
  if (crossings.length === 0) return null
  return (
    <div className="mt-3 first:mt-0">
      <p className={cn('font-medium', highlightTones[tone])}>{title}</p>
      <ul aria-label={title} className="mt-1">
        {crossings.map((crossing) => (
          <li className="border-t border-border py-1.5" key={`${crossing.source_path}\0${crossing.target_path}`}>
            <p className="flex min-w-0 flex-wrap items-baseline gap-x-2 font-mono">
              <span className="break-all text-foreground">{crossing.source_path}</span>
              <span aria-label="imports" className="text-muted-foreground">→</span>
              <span className={cn('break-all', crossing.severity === 'Anyone' ? 'text-danger-strong' : 'text-warning-strong')}>
                {crossing.target_path}
              </span>
            </p>
            <p className="mt-0.5 flex flex-wrap items-center gap-2 text-muted-foreground">
              <span>
                {views.zoneName(crossing.source_label)} imports {views.zoneName(crossing.target_label)}; hidden from{' '}
                {crossing.exposed_views.map((view) => views.name(view)).join(', ')}
              </span>
              <Badge variant={crossing.severity === 'Anyone' ? 'danger' : 'warning'}>
                {crossing.severity === 'Anyone' ? 'Open view' : 'Assigned readers'}
              </Badge>
            </p>
          </li>
        ))}
      </ul>
    </div>
  )
}

type RequestDependencyDiffPresentation =
  | { kind: 'hidden' }
  | { kind: 'failed'; label: string }
  | {
    kind: 'diff'
    newCrossings: RepositoryDependencyFindingResponse[]
    resolvedCrossings: RepositoryDependencyFindingResponse[]
    highlights: { label: string; tone: keyof typeof highlightTones }[]
    incomplete: string | null
    meta: string | null
  }

function requestDependencyDiffPresentation({
  refreshError,
  refreshing,
  response,
}: {
  refreshError: string | null
  refreshing: boolean
  response: RepositoryRequestDependencyDiffResponse | null
}): RequestDependencyDiffPresentation {
  if (!response && refreshError !== null) return { kind: 'failed', label: 'Dependency changes unavailable' }
  if (!response || response.status === 'Pending' || response.status === 'Unsupported') return { kind: 'hidden' }
  const failed = refreshError !== null || response.status === 'Failed'
  const diff = response.diff
  const incomplete = response.status === 'Failed' ? null : response.error
  if (!diff || (incomplete === null && diff.new_crossing_count === 0 && diff.resolved_crossing_count === 0)) {
    return failed
      ? { kind: 'failed', label: refreshError === null && response.error ? response.error : 'Dependency changes unavailable' }
      : { kind: 'hidden' }
  }
  return {
    highlights: highlights(diff.new_crossing_count, diff.resolved_crossing_count, incomplete !== null),
    incomplete,
    kind: 'diff',
    meta: failed
      ? 'Update failed; showing earlier dependency changes'
      : refreshing || response.status === 'Updating' ? 'Updating…' : null,
    newCrossings: diff.new_crossings,
    resolvedCrossings: diff.resolved_crossings,
  }
}

function highlights(introduced: number, resolved: number, incomplete: boolean) {
  const items: { label: string; tone: keyof typeof highlightTones }[] = []
  if (introduced > 0) items.push({ label: `${introduced} new broken ${introduced === 1 ? 'import' : 'imports'}`, tone: 'danger' })
  if (resolved > 0) items.push({ label: `${resolved} fixed`, tone: 'success' })
  if (incomplete) items.push({ label: 'Check incomplete', tone: 'warning' })
  return items
}
