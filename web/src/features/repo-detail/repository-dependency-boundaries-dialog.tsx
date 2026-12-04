import type { RepoViews } from '../../api/repo-views'
import type { RepositoryDependencyGapResponse, ViewId } from '../../api/types.generated'
import { NavigationSearch } from '../../components/navigation-search'
import { Badge } from '../../components/ui/badge'
import { Button } from '../../components/ui/button'
import { DialogDescription, DialogHeader, DialogTitle } from '../../components/ui/dialog'
import { Select } from '../../components/ui/select'
import { ToggleGroup, ToggleGroupItem } from '../../components/ui/toggle-group'
import { cn } from '../../lib/utils'
import { ArrowLeft, ChevronRight } from 'lucide-react'
import { useState } from 'react'
import { CiPill } from './repo-ci-ledger'
import {
  filterCoverageGaps,
  filterViewBoundaries,
  type DependencyClosureSummary,
  type ViewBoundaryFilter,
  type ViewBoundaryGroup,
  type ViewBoundaryRow,
  type ViewFlowItem,
} from './repository-dependency-closure-model'
import type {
  ProjectionDivergence,
  ProjectionsPresentation,
  ProjectionViewRow,
} from './repository-dependency-projections-model'

export type ActiveDependencySimulation = {
  path: string
  targetView: ViewId
  pending: boolean
  refreshing: boolean
  stale: boolean
  error: string | null
  beforeCrossings: number | null
  afterCrossings: number | null
}

export function viewAudienceLabel(viewId: ViewId, views: Pick<RepoViews, 'get' | 'includedNames'>) {
  const definition = views.get(viewId)
  if (definition?.readers === 'anyone') return 'Anyone'
  const includes = views.includedNames(viewId)
  if (includes === 'all') return 'Full repo'
  if (includes.length === 0) return 'Assigned'
  return `Assigned, includes ${includes.join(', ')}`
}

export function ViewBoundariesDialogBody({
  activeSimulation,
  onResetSimulation,
  onSelectFilePath,
  onSimulateMove,
  projections,
  summary,
  views,
}: {
  activeSimulation: ActiveDependencySimulation | null
  onResetSimulation: () => void
  onSelectFilePath: (path: string) => void
  onSimulateMove: (path: string, targetView: ViewId) => void
  projections: ProjectionsPresentation | null
  summary: DependencyClosureSummary
  views: Pick<RepoViews, 'full' | 'get' | 'includedNames' | 'name'>
}) {
  const [selectedViewId, setSelectedViewId] = useState<ViewId | null>(null)
  const [query, setQuery] = useState('')
  const [filter, setFilter] = useState<ViewBoundaryFilter>('all')

  const selectedView = selectedViewId
    ? summary.views.find((view) => view.viewId === selectedViewId) ?? null
    : null

  if (selectedView) {
    const projectionRow = projections?.kind === 'views'
      ? projections.rows.find((row) => row.viewId === selectedView.viewId) ?? null
      : null
    return (
      <ViewBoundaryDetail
        activeSimulation={activeSimulation}
        allViews={summary.views}
        onBack={() => setSelectedViewId(null)}
        onResetSimulation={onResetSimulation}
        onSelectFilePath={onSelectFilePath}
        onSelectView={setSelectedViewId}
        onSimulateMove={onSimulateMove}
        projection={projectionRow}
        projections={projections}
        view={selectedView}
        views={views}
      />
    )
  }

  const effectiveFilter = summary.brokenViews.length > 0 ? filter : 'all'
  const visibleViews = filterViewBoundaries(summary.views, query, effectiveFilter)
  const description = summary.crossingCount === 0
    ? `All ${summary.views.length} views are self-contained across ${summary.edgeCount.toLocaleString()} confirmed imports. Select a view to inspect its flows.`
    : `${summary.crossingCount.toLocaleString()} broken ${summary.crossingCount === 1 ? 'import' : 'imports'} affecting ${summary.brokenViews.length} of ${summary.views.length} views. Select a view to inspect files and preview fixes.`

  return (
    <>
      <DialogHeader>
        <DialogTitle>View boundaries</DialogTitle>
        <DialogDescription aria-live="polite">{description}</DialogDescription>
      </DialogHeader>
      {activeSimulation && (
        <SimulationNotice
          activeSimulation={activeSimulation}
          onReset={onResetSimulation}
          views={views}
        />
      )}
      {projections?.kind === 'failed' && (
        <p className="border-l-2 border-l-danger py-1 pl-3 text-xs text-danger-strong" role="alert">
          {projections.label}
        </p>
      )}
      <div className="flex flex-wrap items-center gap-2">
        <div className="flex min-w-44 flex-1">
          <NavigationSearch
            clearLabel="Clear view filter"
            label="Find a view or file path"
            onChange={setQuery}
            placeholder="Find a view or file path"
            shortcut={false}
            value={query}
          />
        </div>
        {summary.brokenViews.length > 0 && (
          <ToggleGroup
            aria-label="Filter views"
            onValueChange={(value) => {
              if (value === 'all' || value === 'broken') setFilter(value)
            }}
            type="single"
            value={effectiveFilter}
          >
            <ToggleGroupItem className="h-7" value="all">All ({summary.views.length})</ToggleGroupItem>
            <ToggleGroupItem className="h-7" value="broken">Broken ({summary.brokenViews.length})</ToggleGroupItem>
          </ToggleGroup>
        )}
      </div>
      {visibleViews.length === 0 ? (
        <p className="text-muted-foreground" role="status">
          No views match “{query.trim()}”.
        </p>
      ) : (
        <ul aria-label="View boundaries" className="divide-y divide-border border-t border-border">
          {visibleViews.map((view) => {
            const projectionRow = projections?.kind === 'views'
              ? projections.rows.find((row) => row.viewId === view.viewId) ?? null
              : null
            return (
              <li key={view.viewId}>
                <ViewBoundaryOverviewRow
                  onSelect={() => setSelectedViewId(view.viewId)}
                  projection={projectionRow}
                  view={view}
                  views={views}
                />
              </li>
            )
          })}
        </ul>
      )}
    </>
  )
}

function ViewBoundaryOverviewRow({
  onSelect,
  projection,
  view,
  views,
}: {
  onSelect: () => void
  projection: ProjectionViewRow | null
  view: ViewBoundaryRow
  views: Pick<RepoViews, 'get' | 'includedNames'>
}) {
  const brokenTargets = [...new Set(view.brokenGroups.map((group) => group.targetViewName))]
  const inheritedOnly = view.brokenGroups.length > 0 && view.brokenGroups.every((group) => group.inherited)
  const inheritedSources = [...new Set(view.brokenGroups.filter((group) => group.inherited).map((group) => group.sourceViewName))]
  const allowedTargets = view.dependsOn.filter((flow) => !flow.broken)
  const accentClass = view.brokenTone === 'anyone'
    ? 'border-l-2 border-l-danger pl-2.5'
    : view.brokenTone === 'assigned'
      ? 'border-l-2 border-l-warning pl-2.5'
      : 'pl-1'

  return (
    <button
      className={cn(
        'grid w-full grid-cols-[minmax(0,1fr)_auto] items-center gap-x-3 gap-y-1 py-2.5 pr-1 text-left transition-colors hover:bg-muted/50 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring sm:grid-cols-[140px_minmax(0,1fr)_auto]',
        accentClass,
      )}
      onClick={onSelect}
      type="button"
    >
      <span className="min-w-0">
        <span className="block truncate font-medium leading-5 text-foreground">{view.viewName}</span>
        <span className="block truncate text-xs leading-4 text-muted-foreground">{viewAudienceLabel(view.viewId, views)}</span>
      </span>
      <span className="col-span-full row-start-2 flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground sm:col-span-1 sm:col-start-2 sm:row-start-1">
        {view.brokenCount > 0 ? (
          <>
            <CiPill variant={view.brokenTone === 'anyone' ? 'danger' : 'warning'}>
              {view.brokenCount} broken
            </CiPill>
            <span className="truncate text-foreground">
              → {brokenTargets.join(', ')}
              {inheritedOnly ? ` (via ${inheritedSources.join(', ')})` : ''}
            </span>
          </>
        ) : (
          <>
            <CiPill variant="success">Self-contained</CiPill>
            <span className="truncate">
              {allowedTargets.length === 0
                ? 'internal only'
                : `uses ${allowedTargets.slice(0, 2).map((flow) => flow.viewName).join(', ')}${allowedTargets.length > 2 ? ` +${allowedTargets.length - 2}` : ''}`}
            </span>
          </>
        )}
        {projection?.error && <CiPill variant="danger">Resolution failed</CiPill>}
      </span>
      <span className="col-start-2 row-start-1 flex items-center gap-1.5 font-mono text-xs whitespace-nowrap text-muted-foreground sm:col-start-3">
        <span>{view.fileCount.toLocaleString()} {view.fileCount === 1 ? 'file' : 'files'}</span>
        <ChevronRight aria-hidden="true" className="size-3.5" />
      </span>
    </button>
  )
}

function ViewBoundaryDetail({
  activeSimulation,
  allViews,
  onBack,
  onResetSimulation,
  onSelectFilePath,
  onSelectView,
  onSimulateMove,
  projection,
  projections,
  view,
  views,
}: {
  activeSimulation: ActiveDependencySimulation | null
  allViews: readonly ViewBoundaryRow[]
  onBack: () => void
  onResetSimulation: () => void
  onSelectFilePath: (path: string) => void
  onSelectView: (viewId: ViewId) => void
  onSimulateMove: (path: string, targetView: ViewId) => void
  projection: ProjectionViewRow | null
  projections: ProjectionsPresentation | null
  view: ViewBoundaryRow
  views: Pick<RepoViews, 'full' | 'get' | 'includedNames' | 'name'>
}) {
  const maxOut = Math.max(1, ...view.dependsOn.map((flow) => flow.edgeCount))
  const maxIn = Math.max(1, ...view.usedBy.map((flow) => flow.edgeCount))
  const edgeMeta = projection && projection.counts !== null
    ? `, ${projection.edgeCount.toLocaleString()} projected ${projection.edgeCount === 1 ? 'import' : 'imports'}`
    : ''

  return (
    <>
      <DialogHeader>
        <DialogTitle>{view.viewName}</DialogTitle>
        <DialogDescription>
          {viewAudienceLabel(view.viewId, views)}. {view.fileCount.toLocaleString()} {view.fileCount === 1 ? 'file' : 'files'}{edgeMeta}.
        </DialogDescription>
      </DialogHeader>
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border pb-3">
        <Button className="px-2" onClick={onBack} size="sm" type="button" variant="ghost">
          <ArrowLeft aria-hidden="true" className="size-3.5" />
          <span>All {allViews.length} views</span>
        </Button>
        <Select
          aria-label="Switch view"
          className="min-w-44"
          onChange={(event) => onSelectView(event.target.value)}
          value={view.viewId}
        >
          {allViews.map((candidate) => (
            <option key={candidate.viewId} value={candidate.viewId}>
              {candidate.viewName}{candidate.brokenCount > 0 ? ` (${candidate.brokenCount} broken)` : ''}
            </option>
          ))}
        </Select>
      </div>
      {activeSimulation && (
        <SimulationNotice
          activeSimulation={activeSimulation}
          onReset={onResetSimulation}
          views={views}
        />
      )}
      {view.brokenCount === 0 ? (
        <p className="text-sm text-success-strong">
          Every internal import visible in {view.viewName} resolves to a file its readers can see.
        </p>
      ) : (
        <div className="space-y-3">
          <div className="flex flex-wrap items-baseline justify-between gap-2">
            <h3 className="text-xs font-semibold text-foreground">Broken imports ({view.brokenCount})</h3>
            <span className="text-xs text-muted-foreground">Hidden from {view.viewName} readers</span>
          </div>
          {view.brokenGroups.map((group) => (
            <BrokenBoundaryGroup
              group={group}
              key={group.key}
              onSelectFilePath={onSelectFilePath}
              onSimulateMove={onSimulateMove}
              views={views}
            />
          ))}
        </div>
      )}
      <div className="space-y-2 border-t border-border pt-3">
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <h3 className="text-xs font-semibold text-foreground">Boundary flows</h3>
          <span className="text-xs text-muted-foreground">Click a view to inspect it</span>
        </div>
        <div className="grid gap-5 sm:grid-cols-2">
          <FlowColumn
            emptyText="Imports only its own files."
            flows={view.dependsOn}
            hint={`Views ${view.viewName} imports from`}
            maxCount={maxOut}
            onSelectView={onSelectView}
            title="Depends on"
          />
          <FlowColumn
            emptyText={`No other view imports from ${view.viewName}.`}
            flows={view.usedBy}
            hint={`Views importing files in ${view.viewName}`}
            maxCount={maxIn}
            onSelectView={onSelectView}
            title="Used by"
          />
        </div>
      </div>
      <ImportResolutionSection
        isFullView={views.full === view.viewId}
        onSelectFilePath={onSelectFilePath}
        projection={projection}
        projections={projections}
        viewName={view.viewName}
      />
    </>
  )
}

function ImportResolutionSection({ isFullView, onSelectFilePath, projection, projections, viewName }: {
  isFullView: boolean
  onSelectFilePath: (path: string) => void
  projection: ProjectionViewRow | null
  projections: ProjectionsPresentation | null
  viewName: string
}) {
  if (isFullView) {
    return (
      <div className="flex flex-wrap items-baseline justify-between gap-2 border-t border-border pt-3 text-xs">
        <h3 className="font-semibold text-foreground">Import resolution</h3>
        <span className="text-muted-foreground">Full-repo baseline</span>
      </div>
    )
  }

  return (
    <div className="space-y-2 border-t border-border pt-3 text-xs">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="font-semibold text-foreground">Import resolution</h3>
        {projection && <Badge variant={projection.status.variant}>{projection.status.label}</Badge>}
      </div>
      {projections?.kind === 'views' && (
        <p className={projections.refreshFailed ? 'text-danger-strong' : 'text-muted-foreground'} role={projections.refreshFailed ? 'alert' : undefined}>
          {projections.meta}
        </p>
      )}
      {projections === null || projections.kind === 'loading' || projections.kind === 'pending' ? (
        <p className="text-muted-foreground">Analyzing view import resolution…</p>
      ) : projections.kind === 'failed' ? (
        <p className="text-danger-strong" role="alert">{projections.label}</p>
      ) : projection === null ? (
        <p className="text-muted-foreground">No separate view projection recorded for {viewName}.</p>
      ) : (
        <>
          {projection.error && <p className="text-danger-strong" role="alert">{projection.error}</p>}
          {projection.divergenceSummary && (
            <p className={projection.divergences.length > 0 ? 'text-warning-strong' : 'text-muted-foreground'}>
              {projection.divergenceSummary}
            </p>
          )}
          {projection.divergences.length > 0 && (
            <ul aria-label={`${viewName} imports that resolve differently`} className="divide-y divide-border">
              {projection.divergences.map((divergence) => (
                <DivergenceRow
                  divergence={divergence}
                  key={divergence.key}
                  onSelectFilePath={onSelectFilePath}
                />
              ))}
            </ul>
          )}
        </>
      )}
    </div>
  )
}

function BrokenBoundaryGroup({
  group,
  onSelectFilePath,
  onSimulateMove,
  views,
}: {
  group: ViewBoundaryGroup
  onSelectFilePath: (path: string) => void
  onSimulateMove: (path: string, targetView: ViewId) => void
  views: Pick<RepoViews, 'name'>
}) {
  const accent = group.tone === 'anyone' ? 'border-l-danger' : 'border-l-warning'
  const targetTone = group.tone === 'anyone' ? 'text-danger-strong' : 'text-warning-strong'
  return (
    <div className="space-y-1">
      <div className={cn('flex flex-wrap items-center justify-between gap-2 border-b border-border border-l-2 py-1.5 pl-2.5 text-xs', accent)}>
        <span className="font-medium text-foreground">
          {group.sourceViewName} → {group.targetViewName}
          {group.inherited && (
            <span className="ml-1.5 font-normal text-muted-foreground">(inherited from {group.sourceViewName})</span>
          )}
          <span className="ml-2 font-normal text-muted-foreground">
            Hidden from {group.exposedViews.map((id) => views.name(id)).join(', ')}
          </span>
        </span>
        <CiPill variant={group.tone === 'anyone' ? 'danger' : 'warning'}>{group.edgeCount} broken</CiPill>
      </div>
      <ul aria-label={`${group.sourceViewName} imports from ${group.targetViewName}`} className="divide-y divide-border">
        {group.samples.map((edge) => (
          <li
            className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-3 gap-y-1.5 py-2 pl-2.5 text-xs"
            key={`${edge.source_path}\0${edge.target_path}`}
          >
            <div className="min-w-0 space-y-0.5">
              <button
                className="block max-w-full rounded text-left font-mono text-foreground [overflow-wrap:anywhere] hover:underline focus-visible:outline-2 focus-visible:outline-ring"
                onClick={() => onSelectFilePath(edge.source_path)}
                type="button"
              >
                {edge.source_path}
              </button>
              <div className="flex flex-wrap items-baseline gap-x-1.5 text-muted-foreground">
                <span>↳ imports</span>
                <button
                  className={cn('rounded text-left font-mono [overflow-wrap:anywhere] hover:underline focus-visible:outline-2 focus-visible:outline-ring', targetTone)}
                  onClick={() => onSelectFilePath(edge.target_path)}
                  type="button"
                >
                  {edge.target_path}
                </button>
                <span>in {group.targetViewName}</span>
              </div>
            </div>
            <Button
              onClick={() => onSimulateMove(edge.target_path, group.sourceViewId)}
              size="sm"
              type="button"
              variant="secondary"
            >
              Simulate moving to {group.sourceViewName}
            </Button>
          </li>
        ))}
      </ul>
      {group.hiddenSampleCount > 0 && (
        <p className="pl-2.5 text-xs text-muted-foreground">
          {group.hiddenSampleCount} more {group.hiddenSampleCount === 1 ? 'import' : 'imports'} not shown
        </p>
      )}
    </div>
  )
}

function FlowColumn({
  emptyText,
  flows,
  hint,
  maxCount,
  onSelectView,
  title,
}: {
  emptyText: string
  flows: readonly ViewFlowItem[]
  hint: string
  maxCount: number
  onSelectView: (viewId: ViewId) => void
  title: string
}) {
  return (
    <div className="min-w-0">
      <p className="text-xs font-semibold text-foreground">{title}</p>
      <p className="mb-2 text-xs text-muted-foreground">{hint}</p>
      {flows.length === 0 ? (
        <p className="text-xs text-muted-foreground">{emptyText}</p>
      ) : (
        <ul className="space-y-1">
          {flows.map((flow) => {
            const width = Math.max(8, Math.round((flow.edgeCount / maxCount) * 100))
            const barTone = flow.tone === 'anyone'
              ? 'bg-danger'
              : flow.tone === 'assigned'
                ? 'bg-warning'
                : 'bg-success'
            const valueTone = flow.tone === 'anyone'
              ? 'font-semibold text-danger-strong'
              : flow.tone === 'assigned'
                ? 'font-semibold text-warning-strong'
                : 'text-muted-foreground'
            return (
              <li key={`${flow.viewId}:${flow.broken ? 'broken' : 'safe'}`}>
                <button
                  className="-mx-1.5 flex w-[calc(100%+0.75rem)] flex-col gap-1 rounded px-1.5 py-1 text-left transition-colors hover:bg-muted/60 focus-visible:outline-2 focus-visible:outline-ring"
                  onClick={() => onSelectView(flow.viewId)}
                  type="button"
                >
                  <span className="flex items-baseline justify-between gap-2 text-xs">
                    <span className="truncate text-foreground">{flow.viewName}</span>
                    <span className={cn('font-mono tabular-nums whitespace-nowrap', valueTone)}>
                      {flow.edgeCount.toLocaleString()}{flow.broken ? ' broken' : ''}
                    </span>
                  </span>
                  <span className="h-1 w-full overflow-hidden rounded-full bg-muted">
                    <span className={cn('block h-full rounded-full', barTone)} style={{ width: `${width}%` }} />
                  </span>
                </button>
              </li>
            )
          })}
        </ul>
      )}
    </div>
  )
}

function DivergenceRow({
  divergence,
  onSelectFilePath,
}: {
  divergence: ProjectionDivergence
  onSelectFilePath: (path: string) => void
}) {
  return (
    <li className="border-l-2 border-l-warning py-2 pl-2.5 text-xs">
      <button
        className="block rounded text-left font-mono text-foreground [overflow-wrap:anywhere] hover:underline focus-visible:outline-2 focus-visible:outline-ring"
        onClick={() => onSelectFilePath(divergence.sourcePath)}
        type="button"
      >
        {divergence.sourcePath}
      </button>
      <p className="mt-0.5 text-muted-foreground">
        {divergence.parts.map((part) => part.kind === 'text' ? (
          <span key={part.key}>{part.text}</span>
        ) : (
          <button
            className="rounded font-mono text-warning-strong [overflow-wrap:anywhere] hover:underline focus-visible:outline-2 focus-visible:outline-ring"
            key={part.key}
            onClick={() => onSelectFilePath(part.path)}
            type="button"
          >
            {part.path}
          </button>
        ))}
      </p>
    </li>
  )
}

function SimulationNotice({
  activeSimulation,
  onReset,
  views,
}: {
  activeSimulation: ActiveDependencySimulation
  onReset: () => void
  views: Pick<RepoViews, 'name'>
}) {
  const targetName = views.name(activeSimulation.targetView)
  const borderClass = activeSimulation.error
    ? 'border-l-danger'
    : activeSimulation.stale
      ? 'border-l-warning'
      : 'border-l-success'

  return (
    <div
      className={cn('flex flex-wrap items-center justify-between gap-2 border-l-2 py-1.5 pl-3 text-xs', borderClass)}
      role="status"
    >
      <div className="min-w-0 text-foreground">
        {activeSimulation.pending || activeSimulation.refreshing ? (
          <span>
            {activeSimulation.refreshing ? 'Refreshing simulation' : 'Simulating'}{' '}
            <code className="font-mono">{activeSimulation.path}</code> → <strong>{targetName}</strong>…
          </span>
        ) : activeSimulation.error ? (
          <span className="text-danger-strong">{activeSimulation.error}</span>
        ) : activeSimulation.stale ? (
          <span className="text-warning-strong">
            Preview for <code className="font-mono">{activeSimulation.path}</code> is out of date after repository changes; showing current boundaries.
          </span>
        ) : (
          <span>
            <strong className="text-success-strong">Previewing:</strong>{' '}
            <code className="font-mono [overflow-wrap:anywhere]">{activeSimulation.path}</code> → <strong>{targetName}</strong>
            {activeSimulation.beforeCrossings !== null && activeSimulation.afterCrossings !== null && (
              <> ({activeSimulation.beforeCrossings} → {activeSimulation.afterCrossings} broken across repo)</>
            )}
            . Nothing is saved.
          </span>
        )}
      </div>
      <Button className="h-6 px-2" onClick={onReset} size="sm" type="button" variant="ghost">
        Reset
      </Button>
    </div>
  )
}

export function CoverageGapsDialogBody({
  analyzedFileCount,
  gaps,
  onSelectFilePath,
  unsupportedFileCount,
}: {
  analyzedFileCount: number
  gaps: readonly RepositoryDependencyGapResponse[]
  onSelectFilePath: (path: string) => void
  unsupportedFileCount: number
}) {
  const [query, setQuery] = useState('')
  const visible = filterCoverageGaps(gaps, query)
  const unsupportedNote = unsupportedFileCount > 0
    ? ` ${unsupportedFileCount.toLocaleString()} other ${unsupportedFileCount === 1 ? 'file was' : 'files were'} not checked.`
    : ''

  return (
    <>
      <DialogHeader>
        <DialogTitle>Coverage gaps</DialogTitle>
        <DialogDescription aria-live="polite">
          {gaps.length} {gaps.length === 1 ? 'gap' : 'gaps'} across {analyzedFileCount.toLocaleString()} analyzed {analyzedFileCount === 1 ? 'file' : 'files'}.{unsupportedNote}
        </DialogDescription>
      </DialogHeader>
      <NavigationSearch
        clearLabel="Clear gap filter"
        label="Filter coverage gaps"
        onChange={setQuery}
        placeholder="Filter by file path or reason"
        shortcut={false}
        value={query}
      />
      {visible.length === 0 ? (
        <p className="text-muted-foreground" role="status">
          No gaps match “{query.trim()}”.
        </p>
      ) : (
        <ul aria-label="Dependency coverage gaps" className="divide-y divide-border border-t border-border">
          {visible.map((gap) => (
            <li
              className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1 py-2 text-xs"
              key={`${gap.path}\0${gap.reason}`}
            >
              {gap.path === '.' ? (
                <span className="font-medium text-foreground">Repository</span>
              ) : (
                <button
                  className="rounded text-left font-mono text-foreground [overflow-wrap:anywhere] hover:underline focus-visible:outline-2 focus-visible:outline-ring"
                  onClick={() => onSelectFilePath(gap.path)}
                  type="button"
                >
                  {gap.path}
                </button>
              )}
              <span className="text-muted-foreground [overflow-wrap:anywhere]">{gap.reason}</span>
            </li>
          ))}
        </ul>
      )}
    </>
  )
}
