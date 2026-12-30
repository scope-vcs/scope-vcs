import type { RepoViews } from '../../api/repo-views'
import type { RepositoryDependencyGapResponse, ViewId, ZoneId } from '../../api/types.generated'
import { LongList } from '../../components/long-list'
import { NavigationSearch } from '../../components/navigation-search'
import { Badge } from '../../components/ui/badge'
import { Button } from '../../components/ui/button'
import { DialogDescription, DialogHeader, DialogTitle } from '../../components/ui/dialog'
import { Select } from '../../components/ui/select'
import { ToggleGroup, ToggleGroupItem } from '../../components/ui/toggle-group'
import { cn } from '../../lib/utils'
import { ArrowLeft, ChevronRight } from 'lucide-react'
import { useState } from 'react'
import { CiStatus } from './repo-ci-ledger'
import type { VisibilityPreview } from './repository-dependency-what-if-model'
import { FlowColumn } from './repository-dependency-flow-column'
import { DependencyFilePathButton, DependencyImportEdge } from './repository-file-reachability'
import {
  filterCoverageGaps,
  filterViewBoundaries,
  type DependencyClosureSummary,
  type ViewBoundaryFilter,
  type ViewBoundaryGroup,
  type ViewBoundaryRow,
} from './repository-dependency-closure-model'
import type {
  ProjectionDivergence,
  ProjectionsPresentation,
  ProjectionViewRow,
} from './repository-dependency-projections-model'

export type ActiveDependencySimulation = VisibilityPreview & {
  label: string
  pending: boolean
  refreshing: boolean
  stale: boolean
  error: string | null
  beforeCrossings: number | null
  afterCrossings: number | null
}

function viewAudienceLabel(viewId: ViewId, views: Pick<RepoViews, 'get' | 'zoneName' | 'zonesOf'>) {
  const definition = views.get(viewId)
  if (definition?.readers === 'anyone') return 'Anyone'
  const zones = views.zonesOf(viewId)
  if (zones === 'all') return 'Full repo'
  if (zones.length === 0) return 'Assigned, no zones'
  return `Assigned, shows ${zones.map(views.zoneName).join(', ')}`
}

type ViewBoundaryDialogProps = {
  activeSimulation: ActiveDependencySimulation | null
  onResetSimulation: () => void
  onSelectFilePath: (path: string) => void
  onSimulateMove: (path: string, targetZone: ZoneId) => void
  projections: ProjectionsPresentation | null
  views: Pick<RepoViews, 'full' | 'get' | 'name' | 'zoneName' | 'zonesOf'>
}

function projectionFor(projections: ProjectionsPresentation | null, viewId: ViewId) {
  return projections?.kind === 'views' ? projections.rows.find((row) => row.viewId === viewId) ?? null : null
}

export function ViewBoundariesDialogBody({
  summary,
  ...props
}: ViewBoundaryDialogProps & { summary: DependencyClosureSummary }) {
  const { activeSimulation, onResetSimulation, projections, views } = props
  const [selectedViewId, setSelectedViewId] = useState<ViewId | null>(null)
  const [query, setQuery] = useState('')
  const [filter, setFilter] = useState<ViewBoundaryFilter>('all')

  const selectedView = selectedViewId
    ? summary.views.find((view) => view.viewId === selectedViewId) ?? null
    : null

  if (selectedView) {
    return (
      <ViewBoundaryDetail
        {...props}
        allViews={summary.views}
        onBack={() => setSelectedViewId(null)}
        onSelectView={setSelectedViewId}
        projection={projectionFor(projections, selectedView.viewId)}
        view={selectedView}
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
          {visibleViews.map((view) => (
            <li key={view.viewId}>
              <ViewBoundaryOverviewRow
                onSelect={() => setSelectedViewId(view.viewId)}
                projection={projectionFor(projections, view.viewId)}
                view={view}
                views={views}
              />
            </li>
          ))}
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
  views: Pick<RepoViews, 'get' | 'zoneName' | 'zonesOf'>
}) {
  const brokenTargets = [...new Set(view.brokenGroups.map((group) => group.targetZoneName))]
  const inheritedOnly = view.brokenGroups.length > 0 && view.brokenGroups.every((group) => group.inherited)
  const inheritedSources = [...new Set(view.brokenGroups.filter((group) => group.inherited).map((group) => group.sourceZoneName))]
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
            <CiStatus variant={view.brokenTone === 'anyone' ? 'danger' : 'warning'}>
              {view.brokenCount} broken
            </CiStatus>
            <span className="truncate text-foreground">
              → {brokenTargets.join(', ')}
              {inheritedOnly ? ` (via ${inheritedSources.join(', ')})` : ''}
            </span>
          </>
        ) : (
          <>
            <CiStatus variant="success">Self-contained</CiStatus>
            <span className="truncate">
              {allowedTargets.length === 0
                ? 'internal only'
                : `uses ${allowedTargets.slice(0, 2).map((flow) => flow.name).join(', ')}${allowedTargets.length > 2 ? ` +${allowedTargets.length - 2}` : ''}`}
            </span>
          </>
        )}
        {projection?.error && <CiStatus variant="danger">Resolution failed</CiStatus>}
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
}: ViewBoundaryDialogProps & {
  allViews: readonly ViewBoundaryRow[]
  onBack: () => void
  onSelectView: (viewId: ViewId) => void
  projection: ProjectionViewRow | null
  view: ViewBoundaryRow
}) {
  const maxOut = Math.max(1, ...view.dependsOn.map((flow) => flow.edgeCount))
  const maxIn = Math.max(1, ...view.usedBy.map((flow) => flow.edgeCount))
  const viewIds = new Set<string>(allViews.map((candidate) => candidate.viewId))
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
          className="min-w-44 max-w-full"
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
          <span className="text-xs text-muted-foreground">Click a zone or view to inspect it</span>
        </div>
        <div className="grid gap-5 sm:grid-cols-2">
          <FlowColumn
            emptyText="Imports only its own files."
            flows={view.dependsOn}
            hint={`Zones ${view.viewName} imports from`}
            maxCount={maxOut}
            onSelectView={onSelectView}
            viewIds={viewIds}
            title="Depends on"
          />
          <FlowColumn
            emptyText={`No other view imports from ${view.viewName}.`}
            flows={view.usedBy}
            hint={`Views importing files in ${view.viewName}`}
            maxCount={maxIn}
            onSelectView={onSelectView}
            viewIds={viewIds}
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
  onSimulateMove: (path: string, targetZone: ZoneId) => void
  views: Pick<RepoViews, 'name'>
}) {
  const accent = group.tone === 'anyone' ? 'border-l-danger' : 'border-l-warning'
  const targetTone = group.tone === 'anyone' ? 'text-danger-strong' : 'text-warning-strong'
  return (
    <div className="space-y-1">
      <div className={cn('flex flex-wrap items-center justify-between gap-2 border-b border-border border-l-2 py-1.5 pl-2.5 text-xs', accent)}>
        <span className="font-medium text-foreground">
          {group.sourceZoneName} → {group.targetZoneName}
          {group.inherited && (
            <span className="ml-1.5 font-normal text-muted-foreground">(inherited from {group.sourceZoneName})</span>
          )}
          <span className="ml-2 font-normal text-muted-foreground">
            Hidden from {group.exposedViews.map((id) => views.name(id)).join(', ')}
          </span>
        </span>
        <CiStatus variant={group.tone === 'anyone' ? 'danger' : 'warning'}>{group.edgeCount} broken</CiStatus>
      </div>
      <ul aria-label={`${group.sourceZoneName} imports from ${group.targetZoneName}`} className="divide-y divide-border">
        {group.samples.map((edge) => (
          <li
            className="grid grid-cols-1 items-center gap-x-3 gap-y-1.5 py-2 pl-2.5 text-xs sm:grid-cols-[minmax(0,1fr)_auto]"
            key={`${edge.source_path}\0${edge.target_path}`}
          >
            <DependencyImportEdge
              className="min-w-0"
              onSelectFilePath={onSelectFilePath}
              sourcePath={edge.source_path}
              targetPath={edge.target_path}
              targetTone={targetTone}
            >
              <span>in {group.targetZoneName}</span>
            </DependencyImportEdge>
            <Button
              className="h-auto min-h-8 max-w-full justify-self-start py-1 whitespace-normal wrap-anywhere sm:max-w-56"
              onClick={() => onSimulateMove(edge.target_path, group.sourceZoneId)}
              size="sm"
              type="button"
              variant="secondary"
            >
              Simulate moving to {group.sourceZoneName}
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

function DivergenceRow({
  divergence,
  onSelectFilePath,
}: {
  divergence: ProjectionDivergence
  onSelectFilePath: (path: string) => void
}) {
  return (
    <li className="border-l-2 border-l-warning py-2 pl-2.5 text-xs">
      <DependencyFilePathButton
        className="block text-foreground"
        onSelectFilePath={onSelectFilePath}
        path={divergence.sourcePath}
      />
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
  views: Pick<RepoViews, 'zoneName'>
}) {
  const targetName = views.zoneName(activeSimulation.targetZone)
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
            <code className="font-mono">{activeSimulation.label}</code> → <strong>{targetName}</strong>…
          </span>
        ) : activeSimulation.error ? (
          <span className="text-danger-strong">{activeSimulation.error}</span>
        ) : activeSimulation.stale ? (
          <span className="text-warning-strong">
            Preview for <code className="font-mono">{activeSimulation.label}</code> is out of date after repository changes; showing current boundaries.
          </span>
        ) : (
          <span>
            <strong className="text-success-strong">Previewing:</strong>{' '}
            <code className="font-mono [overflow-wrap:anywhere]">{activeSimulation.label}</code> → <strong>{targetName}</strong>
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
        <LongList
          className="border-t border-border [--row-height:2.8rem]"
          label="Dependency coverage gaps"
          rowClassName="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1 py-2 text-xs"
          rowKey={(gap) => `${gap.path}\0${gap.reason}`}
          rows={visible}
          renderRow={(gap) => (
            <>
              {gap.path === '.' ? (
                <span className="font-medium text-foreground">Repository</span>
              ) : (
                <DependencyFilePathButton className="text-foreground" onSelectFilePath={onSelectFilePath} path={gap.path} />
              )}
              <span className="text-muted-foreground [overflow-wrap:anywhere]">{gap.reason}</span>
            </>
          )}
        />
      )}
    </>
  )
}
