import type { RepoViews } from '@/api/repo-views'
import type { ReadableRepoSummary, RepoParams } from '@/api/types'
import type { RepositoryDependencyFindingResponse, RequestSummaryResponse } from '@/api/types.generated'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { useCachedResource } from '@/lib/use-cached-resource'
import { cn } from '@/lib/utils'
import { loadRepositoryRequestDependencies } from '@/routes/-repo-dependency-actions'
import { ChevronDown, Network } from 'lucide-react'
import { useCallback, useId, useState } from 'react'
import '../requests/checks/request-checks.css'
import { useRepoViews } from './repo-layout-context'
import {
  repositoryRequestDependenciesIdentity,
  repositoryRequestDependenciesResource,
} from './repository-dependency-map-resources'
import { requestDependencyDiffPresentation } from './repository-request-dependency-diff-model'

const highlightTones = {
  danger: 'text-danger-strong',
  muted: 'text-muted-foreground',
  success: 'text-success-strong',
} as const

const FLUSH_LEFT_ICON_VIEW_BOX = '1 0 24 24'

function DependencyIcon() {
  return <Network viewBox={FLUSH_LEFT_ICON_VIEW_BOX} />
}

export function RepositoryRequestDependencyDiff({
  params,
  repo,
  request,
  viewerId,
}: {
  params: RepoParams
  repo: ReadableRepoSummary
  request: RequestSummaryResponse
  viewerId: string | null
}) {
  const [open, setOpen] = useState(false)
  const panelId = useId()
  const views = useRepoViews()
  const readsFullView = views.full !== null && views.mayRead(repo.access.view, views.full)
  const change = request.permissions.can_read_change ? request.change : null
  const identity = readsFullView && change && repo.lifecycle_state === 'Ready'
    ? repositoryRequestDependenciesIdentity(repo, viewerId, request.id)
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
  if (!identity) return null
  const presentation = requestDependencyDiffPresentation({
    refreshError: resource.error,
    refreshing: resource.refreshing,
    response: resource.value,
  })
  if (presentation.kind === 'hidden') return null
  if (presentation.kind === 'failed') {
    return (
      <section aria-label="Dependency changes" className="request-dependency-diff min-w-0 px-(--app-inset) py-2">
        <div className="request-dependency-diff-line flex min-w-0 flex-wrap items-center gap-2 text-[13px] leading-5 text-muted-foreground">
          <span aria-hidden="true" className="request-dependency-diff-slot">
            <DependencyIcon />
          </span>
          <span className="text-danger-strong">{presentation.label}</span>
          <Button className="h-6 px-1.5 text-xs" onClick={resource.retry} size="sm" type="button" variant="ghost">Retry</Button>
        </div>
      </section>
    )
  }
  return (
    <section aria-label="Dependency changes" className="request-dependency-diff min-w-0 px-(--app-inset) py-2">
      <div className="request-dependency-diff-line flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1 text-[13px] leading-5">
        <button
          aria-controls={panelId}
          aria-expanded={open}
          className="request-check-toggle"
          onClick={() => setOpen((current) => !current)}
          type="button"
        >
          <span aria-hidden="true" className="request-dependency-diff-slot text-muted-foreground">
            <DependencyIcon />
          </span>
          <span className="shrink-0">Dependencies</span>
          <span className="font-mono text-xs font-normal tabular-nums text-muted-foreground">{presentation.edges}</span>
          <ChevronDown aria-hidden="true" />
        </button>
        {presentation.highlights.map((item) => (
          <span className={cn('text-xs', highlightTones[item.tone])} key={item.label}>{item.label}</span>
        ))}
        {presentation.meta && <span className="text-xs text-muted-foreground">{presentation.meta}</span>}
      </div>
      {open ? (
        <div className="mt-2 max-w-4xl text-xs" id={panelId}>
          <CrossingList crossings={presentation.newCrossings} title="New crossings" tone="danger" views={views} />
          <CrossingList crossings={presentation.resolvedCrossings} title="Resolved crossings" tone="success" views={views} />
          {presentation.unreferencedFiles.length > 0 && (
            <div className="mt-3 first:mt-0">
              <p className="font-medium text-foreground">Files with no known references after this change</p>
              <ul aria-label="Files with no known references after this change" className="mt-1">
                {presentation.unreferencedFiles.map((path) => (
                  <li className="break-all border-t border-border py-1.5 font-mono text-muted-foreground" key={path}>{path}</li>
                ))}
              </ul>
            </div>
          )}
          {presentation.newCrossings.length === 0 && presentation.resolvedCrossings.length === 0
            && presentation.unreferencedFiles.length === 0 && (
            <p className="text-muted-foreground">Imports changed; no files became hidden from their importers&apos; readers.</p>
          )}
        </div>
      ) : null}
    </section>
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
