import type { ReadableRepoSummary, RepoParams } from '@/api/types'
import type { ViewId, ZoneId } from '@/api/types.generated'
import { SectionRow, SectionRows } from '@/components/section-rows'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogTrigger } from '@/components/ui/dialog'
import { TextSkeleton } from '@/components/ui/skeleton'
import { displayRouteFilePath } from '@/lib/route-file'
import { useCachedResource } from '@/lib/use-cached-resource'
import {
  loadRepositoryDependencyClosure,
  loadRepositoryDependencyProjections,
  loadRepositoryDependencyWhatIf,
} from '@/routes/-repo-dependency-actions'
import { useAuth } from '@clerk/tanstack-react-start'
import { Link, useNavigate } from '@tanstack/react-router'
import { Network } from 'lucide-react'
import { useCallback, useState, type ReactNode } from 'react'
import { CiLedgerNote, CiLedgerRow, CiPill, CiStrip } from './repo-ci-ledger'
import { useRepoViews } from './repo-layout-context'
import {
  CoverageGapsDialogBody,
  ViewBoundariesDialogBody,
  type ActiveDependencySimulation,
} from './repository-dependency-boundaries-dialog'
import {
  closurePresentation,
  type ClosurePresentation,
  type DependencyClosureSummary,
} from './repository-dependency-closure-model'
import {
  dependencyResourceKey,
  repositoryDependencyClosureResource,
  repositoryDependencyProjectionsResource,
  repositoryDependencyWhatIfResource,
} from './repository-dependency-map-resources'
import { projectionsPresentation, type ProjectionsPresentation } from './repository-dependency-projections-model'
import { RuleSimulatorDialogBody } from './repository-dependency-what-if'
import { previewBoundarySummary, whatIfPresentation } from './repository-dependency-what-if-model'
import { viewingAsSearch } from './viewing-as'

type SubmittedMove = { path: string; targetZone: ZoneId }

export function RepositoryDependencySection({ params, repo }: { params: RepoParams; repo: ReadableRepoSummary }) {
  const reader = useDependencyReaderIdentity(repo)
  const closure = useRepositoryDependencyClosure({ params, reader, repo })
  const projections = useRepositoryDependencyProjections({ params, reader, repo })
  const [submittedMove, setSubmittedMove] = useState<SubmittedMove | null>(null)
  const whatIf = useRepositoryDependencyWhatIf({ move: submittedMove, params, reader, repo })
  const views = useRepoViews()
  const navigate = useNavigate()
  const fullView = views.full

  if (fullView === null || reader === null || closure.presentation === null) return null
  if (closure.presentation.kind === 'unsupported' || closure.presentation.kind === 'empty') return null

  const openFile = (path: string) => void navigate({
    params,
    search: { file: displayRouteFilePath(path), ...viewingAsSearch(fullView, repo.access.view) },
    to: '/$owner/$repo/code',
  })

  const baseSummary = closure.presentation.kind === 'ready' ? closure.presentation.summary : null
  const simulationAfterSummary = whatIf.result?.kind === 'result' && whatIf.result.afterSummary.kind === 'ready'
    ? whatIf.result.afterSummary.summary
    : null
  const simulationMatchesBase = baseSummary !== null
    && simulationAfterSummary !== null
    && simulationAfterSummary.commitOid === baseSummary.commitOid
  const simulationStale = submittedMove !== null
    && simulationAfterSummary !== null
    && !simulationMatchesBase
  const simulationError = whatIf.error
    ?? (whatIf.result?.kind === 'status' && whatIf.result.tone === 'error' ? whatIf.result.label : null)

  const activeSummary = baseSummary
    ? previewBoundarySummary(
      baseSummary,
      simulationMatchesBase && !whatIf.refreshing && simulationError === null ? simulationAfterSummary : null,
    )
    : null

  const activeSimulation: ActiveDependencySimulation | null = submittedMove
    ? {
      afterCrossings: simulationMatchesBase && whatIf.result?.kind === 'result' ? whatIf.result.crossings.after : null,
      beforeCrossings: simulationMatchesBase && whatIf.result?.kind === 'result' ? whatIf.result.crossings.before : null,
      error: simulationError,
      path: submittedMove.path,
      pending: whatIf.pending,
      refreshing: whatIf.refreshing,
      stale: simulationStale,
      targetZone: submittedMove.targetZone,
    }
    : null

  const simulateMove = (path: string, targetZone: ZoneId) => setSubmittedMove({ path, targetZone })
  const resetSimulation = () => setSubmittedMove(null)

  return (
    <SectionRows>
      <SectionRow
        description="Checks whether every view has all the internal files its code imports."
        icon={<Network className="size-4" />}
        id="dependency-check"
        title="Dependencies"
      >
        <div className="space-y-3 text-sm">
          <ViewBoundariesLedgerRow
            activeSimulation={activeSimulation}
            onResetSimulation={resetSimulation}
            onRetry={closure.retry}
            onSelectFilePath={openFile}
            onSimulateMove={simulateMove}
            presentation={closure.presentation}
            projections={projections}
            summary={activeSummary}
            views={views}
          />
          {activeSummary && baseSummary && (
            <>
              <RuleSimulatorLedgerRow
                activeSimulation={activeSimulation}
                onReset={resetSimulation}
                onSelectFilePath={openFile}
                onSimulate={simulateMove}
                pending={whatIf.pending || whatIf.refreshing}
                result={simulationStale ? null : whatIf.result}
                submittedMove={submittedMove}
                summary={baseSummary}
                views={views}
              />
              <CoverageGapsLedgerRow
                onSelectFilePath={openFile}
                summary={activeSummary}
              />
              <CiStrip className="text-xs text-muted-foreground">
                <span>{activeSummary.meta}</span>
                {activeSummary.languages.length > 0 && (
                  <span>{activeSummary.languages.join(', ')}</span>
                )}
              </CiStrip>
            </>
          )}
        </div>
      </SectionRow>
    </SectionRows>
  )
}

function ViewBoundariesLedgerRow({
  activeSimulation,
  onResetSimulation,
  onRetry,
  onSelectFilePath,
  onSimulateMove,
  presentation,
  projections,
  summary,
  views,
}: {
  activeSimulation: ActiveDependencySimulation | null
  onResetSimulation: () => void
  onRetry: () => void
  onSelectFilePath: (path: string) => void
  onSimulateMove: (path: string, targetZone: ZoneId) => void
  presentation: ClosurePresentation
  projections: ProjectionsPresentation | null
  summary: DependencyClosureSummary | null
  views: ReturnType<typeof useRepoViews>
}) {
  const brokenTone = summary && summary.anyoneCrossingCount > 0 ? 'danger' : 'warning'
  const divergentViews = projections?.kind === 'views'
    ? projections.rows.filter((row) => row.divergences.length > 0)
    : []
  const failedProjectionViews = projections?.kind === 'views'
    ? projections.rows.filter((row) => row.error !== null)
    : []
  const projectionFailed = projections?.kind === 'failed' || failedProjectionViews.length > 0

  return (
    <CiLedgerRow
      action={(
        <DependencyDialogButton disabled={summary === null} label="Inspect">
          {summary && (
            <ViewBoundariesDialogBody
              activeSimulation={activeSimulation}
              onResetSimulation={onResetSimulation}
              onSelectFilePath={onSelectFilePath}
              onSimulateMove={onSimulateMove}
              projections={projections}
              summary={summary}
              views={views}
            />
          )}
        </DependencyDialogButton>
      )}
      label="View boundaries"
      value={presentation.kind === 'failed' ? (
        <>
          <span className="text-danger-strong" role="alert">{presentation.label}</span>
          <Button className="h-6 px-2" onClick={onRetry} size="sm" type="button" variant="ghost">Try again</Button>
        </>
      ) : presentation.kind === 'pending' ? (
        <span>Mapping imports between views…</span>
      ) : summary ? (
        <>
          <CiPill variant={summary.crossingCount === 0 ? 'success' : 'neutral'}>
            {summary.healthyViewCount} / {summary.views.length} self-contained
          </CiPill>
          {summary.crossingCount > 0 ? (
            <CiPill variant={brokenTone}>{summary.crossingCount.toLocaleString()} broken</CiPill>
          ) : (
            <span>{summary.edgeCount.toLocaleString()} {summary.edgeCount === 1 ? 'import' : 'imports'} checked</span>
          )}
          {divergentViews.length > 0 && (
            <CiPill variant="warning">
              {divergentViews.length} {divergentViews.length === 1 ? 'view' : 'views'} diverge
            </CiPill>
          )}
          {projectionFailed && <CiPill variant="danger">Resolution failed</CiPill>}
        </>
      ) : <TextSkeleton length="short" />}
    >
      {summary && summary.brokenViews.length > 0 && (
        <CiLedgerNote tone={summary.anyoneCrossingCount > 0 ? 'danger' : 'muted'}>
          Broken in {summary.brokenViews.map((view) => `${view.viewName} (${view.brokenCount})`).join(', ')}
        </CiLedgerNote>
      )}
    </CiLedgerRow>
  )
}

function RuleSimulatorLedgerRow({
  activeSimulation,
  onReset,
  onSelectFilePath,
  onSimulate,
  pending,
  result,
  submittedMove,
  summary,
  views,
}: {
  activeSimulation: ActiveDependencySimulation | null
  onReset: () => void
  onSelectFilePath: (path: string) => void
  onSimulate: (path: string, targetZone: ZoneId) => void
  pending: boolean
  result: ReturnType<typeof whatIfPresentation> | null
  submittedMove: SubmittedMove | null
  summary: DependencyClosureSummary
  views: ReturnType<typeof useRepoViews>
}) {
  const deltaVariant = result?.kind === 'result'
    ? (result.crossings.tone === 'better' ? 'success' : result.crossings.tone === 'worse' ? 'danger' : 'neutral')
    : 'neutral'

  return (
    <CiLedgerRow
      action={(
        <div className="flex items-center gap-1.5">
          {submittedMove && (
            <Button className="h-7 px-2" onClick={onReset} size="sm" type="button" variant="ghost">Reset</Button>
          )}
          <DependencyDialogButton label="Simulate">
            <RuleSimulatorDialogBody
              error={activeSimulation?.error ?? null}
              initialMove={submittedMove}
              onReset={onReset}
              onSelectFilePath={onSelectFilePath}
              onSimulate={onSimulate}
              pending={pending}
              result={result}
              summary={summary}
              views={views}
            />
          </DependencyDialogButton>
        </div>
      )}
      label="Rule simulator"
      value={submittedMove ? (
        <>
          {pending ? (
            <span>{activeSimulation?.refreshing ? 'Refreshing simulation…' : 'Simulating move…'}</span>
          ) : activeSimulation?.error ? (
            <span className="text-danger-strong" role="alert">{activeSimulation.error}</span>
          ) : activeSimulation?.stale ? (
            <CiPill variant="warning">Preview out of date</CiPill>
          ) : result?.kind === 'result' ? (
            <CiPill variant={deltaVariant}>
              {result.crossings.before} → {result.crossings.after} broken
            </CiPill>
          ) : null}
          <span
            className="inline-block max-w-full truncate rounded border border-border bg-card px-1.5 font-mono text-xs leading-5 text-secondary-foreground sm:max-w-60"
            title={submittedMove.path}
          >
            {submittedMove.path}
          </span>
          <span>→ {views.zoneName(submittedMove.targetZone)}</span>
        </>
      ) : (
        <span>Test moving files across zones without saving</span>
      )}
    />
  )
}

function CoverageGapsLedgerRow({
  onSelectFilePath,
  summary,
}: {
  onSelectFilePath: (path: string) => void
  summary: DependencyClosureSummary
}) {
  const gapCount = summary.gaps.length
  const unsupportedCount = summary.unsupportedFileCount
  const complete = gapCount === 0 && unsupportedCount === 0
  const fileSummary = unsupportedCount > 0
    ? `${summary.analyzedFileCount.toLocaleString()} analyzed, ${unsupportedCount.toLocaleString()} not checked`
    : `${summary.analyzedFileCount.toLocaleString()} ${summary.analyzedFileCount === 1 ? 'file' : 'files'} analyzed`

  return (
    <CiLedgerRow
      action={gapCount > 0 ? (
        <DependencyDialogButton label="Inspect">
          <CoverageGapsDialogBody
            analyzedFileCount={summary.analyzedFileCount}
            gaps={summary.gaps}
            onSelectFilePath={onSelectFilePath}
            unsupportedFileCount={unsupportedCount}
          />
        </DependencyDialogButton>
      ) : null}
      label="Coverage gaps"
      value={(
        <>
          <CiPill variant={complete ? 'success' : 'neutral'}>
            {complete
              ? 'Complete'
              : gapCount > 0
                ? `${gapCount} ${gapCount === 1 ? 'gap' : 'gaps'}`
                : 'Partial'}
          </CiPill>
          <span>{fileSummary}</span>
        </>
      )}
    />
  )
}

function DependencyDialogButton({
  children,
  disabled,
  label,
}: {
  children: ReactNode
  disabled?: boolean
  label: string
}) {
  return (
    <Dialog>
      <DialogTrigger asChild>
        <Button disabled={disabled} size="sm" type="button" variant="secondary">{label}</Button>
      </DialogTrigger>
      {children && <DialogContent className="max-w-[660px]">{children}</DialogContent>}
    </Dialog>
  )
}

function useDependencyReaderIdentity(repo: ReadableRepoSummary) {
  const { isLoaded, userId } = useAuth()
  const views = useRepoViews()
  const readsFullView = views.full !== null && views.mayRead(repo.access.view, views.full)
  return isLoaded && repo.lifecycle_state === 'Ready' && readsFullView
    ? { viewerId: userId ?? null }
    : null
}

function useRepositoryDependencyClosure({
  params,
  reader,
  repo,
}: {
  params: RepoParams
  reader: { viewerId: string | null } | null
  repo: ReadableRepoSummary
}) {
  const views = useRepoViews()
  const { owner, repo: repoName } = params
  const identity = reader ? dependencyResourceKey(repo, reader.viewerId) : null
  const load = useCallback((signal: AbortSignal) => loadRepositoryDependencyClosure({
    data: { owner, repo: repoName },
    signal,
  }), [owner, repoName])
  const resource = useCachedResource({
    fallbackError: 'View dependency map unavailable.',
    identity,
    load,
    resource: repositoryDependencyClosureResource,
    version: String(repo.content_version),
  })

  return {
    presentation: identity
      ? closurePresentation({
        refreshError: resource.error,
        refreshing: resource.refreshing,
        response: resource.value,
        views,
      })
      : null,
    retry: resource.retry,
  }
}

function useRepositoryDependencyProjections({
  params,
  reader,
  repo,
}: {
  params: RepoParams
  reader: { viewerId: string | null } | null
  repo: ReadableRepoSummary
}): ProjectionsPresentation | null {
  const { owner, repo: repoName } = params
  const identity = reader ? dependencyResourceKey(repo, reader.viewerId) : null
  const load = useCallback((signal: AbortSignal) => loadRepositoryDependencyProjections({
    data: { owner, repo: repoName },
    signal,
  }), [owner, repoName])
  const resource = useCachedResource({
    fallbackError: 'View import resolution unavailable.',
    identity,
    load,
    resource: repositoryDependencyProjectionsResource,
    version: String(repo.content_version),
  })

  if (!identity) return null
  return projectionsPresentation({
    refreshError: resource.error,
    refreshing: resource.refreshing,
    response: resource.value,
  })
}

function useRepositoryDependencyWhatIf({
  move,
  params,
  reader,
  repo,
}: {
  move: SubmittedMove | null
  params: RepoParams
  reader: { viewerId: string | null } | null
  repo: ReadableRepoSummary
}) {
  const views = useRepoViews()
  const { owner, repo: repoName } = params
  const identity = reader && move
    ? dependencyResourceKey(repo, reader.viewerId, 'what-if', move.path, move.targetZone)
    : null
  const load = useCallback((signal: AbortSignal) => {
    if (move === null) throw new Error('No visibility change was submitted.')
    return loadRepositoryDependencyWhatIf({
      data: {
        moves: [{ path: move.path, target_zone: move.targetZone }],
        owner,
        repo: repoName,
      },
      signal,
    })
  }, [move, owner, repoName])
  const resource = useCachedResource({
    fallbackError: 'Simulation failed.',
    identity,
    load,
    resource: repositoryDependencyWhatIfResource,
    version: String(repo.content_version),
  })

  return {
    error: resource.error,
    pending: resource.status === 'loading',
    refreshing: resource.refreshing,
    result: resource.value ? whatIfPresentation(resource.value, views) : null,
  }
}

export function RepositoryViewDependencies({ params, repo, view }: {
  params: RepoParams
  repo: ReadableRepoSummary
  view: ViewId
}) {
  const reader = useDependencyReaderIdentity(repo)
  const { presentation } = useRepositoryDependencyClosure({ params, reader, repo })
  if (presentation?.kind !== 'ready') return null
  const { views, gaps, meta, unsupportedFileCount } = presentation.summary
  const row = views.find((candidate) => candidate.viewId === view)
  if (!row) return null
  return (
    <Link className="inline-flex flex-wrap items-center gap-1.5 text-xs hover:underline" hash="dependency-check" params={params} to="/$owner/$repo/settings">
      <Network className="size-3.5" />
      <span>{meta}</span>
      <span aria-hidden="true">·</span>
      {row.brokenCount > 0
        ? `${row.brokenCount} blocked ${row.brokenCount === 1 ? 'import' : 'imports'}`
        : gaps.length || unsupportedFileCount ? 'Partial dependency coverage' : 'No missing internal imports detected'}
    </Link>
  )
}
