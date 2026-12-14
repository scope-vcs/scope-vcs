import { ChevronDown } from 'lucide-react'
import type { ReadableRepoSummary, RepoParams } from '@/api/types'
import type { RepositoryMemberResponse, ZoneId } from '@/api/types.generated'
import { RepositoryViewsSection } from './repo-views-section'
import { ImportPaths } from './repository-import-paths'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogTrigger } from '@/components/ui/dialog'
import { displayRouteFilePath } from '@/lib/route-file'
import { useCachedResource } from '@/lib/use-cached-resource'
import {
  loadRepositoryDependencyClosure,
  loadRepositoryDependencyProjections,
  loadRepositoryDependencyWhatIf,
} from '@/routes/-repo-dependency-actions'
import { useAuth } from '@clerk/tanstack-react-start'
import { useNavigate } from '@tanstack/react-router'
import { useCallback, useState, type ReactNode } from 'react'
import { CiLedgerNote, CiLedgerRow, CiStatus, CiStrip } from './repo-ci-ledger'
import { useRepoViews } from './repo-layout-context'
import {
  CoverageGapsDialogBody,
  ViewBoundariesDialogBody,
  type ActiveDependencySimulation,
} from './repository-dependency-boundaries-dialog'
import {
  closurePresentation,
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
import { previewBoundarySummary, whatIfPresentation, type VisibilityPreview } from './repository-dependency-what-if-model'
import { viewingAsSearch } from './viewing-as'

export function RepositoryVisibilitySection({
  closure,
  members,
  params,
  repo,
}: {
  closure: ReturnType<typeof useRepositoryDependencyClosure>
  members?: RepositoryMemberResponse[]
  params: RepoParams
  repo: ReadableRepoSummary
}) {
  const { presentation, reader } = closure
  const projections = useRepositoryDependencyProjections({ params, reader, repo })
  const [preview, setPreview] = useState<VisibilityPreview | null>(null)
  const whatIf = useRepositoryDependencyWhatIf({ move: preview, params, reader, repo })
  const views = useRepoViews()
  const navigate = useNavigate()
  const fullView = views.full
  const viewProps = { members, params }

  if (fullView === null || !presentation || presentation.kind !== 'ready') {
    return (
      <>
        {presentation && presentation.kind !== 'unsupported' && presentation.kind !== 'empty' && (
          <div className="flex min-h-9 flex-wrap items-center gap-2 text-sm text-muted-foreground" role="status">
            {presentation.kind === 'failed' ? (
              <>
                {presentation.label}
                <Button onClick={closure.retry} size="sm" type="button" variant="ghost">Try again</Button>
              </>
            ) : 'Checking imports…'}
          </div>
        )}
        <RepositoryViewsSection {...viewProps} preview={false} summary={null} />
      </>
    )
  }

  const openFile = (path: string) => void navigate({
    params,
    search: { file: displayRouteFilePath(path), ...viewingAsSearch(fullView, repo.access.view) },
    to: '/$owner/$repo/code',
  })

  const baseSummary = presentation.summary
  const result = whatIf.result
  const after = result?.kind === 'result' && result.afterSummary.kind === 'ready'
    ? result.afterSummary.summary : null
  const error = whatIf.error ?? (closure.failed ? 'Could not refresh imports. Showing the last known results.' : null)
    ?? (result?.kind === 'status' ? result.label : null)
  const pending = whatIf.pending || whatIf.refreshing || (preview !== null && closure.refreshing)
  const activeSummary = previewBoundarySummary(baseSummary, pending || error ? null : after)
  const simulated = activeSummary !== baseSummary
  const stale = result?.kind === 'result' && !pending && !error && !simulated
  const activeSimulation: ActiveDependencySimulation | null = preview && {
    afterCrossings: simulated ? activeSummary.crossingCount : null,
    beforeCrossings: simulated ? baseSummary.crossingCount : null,
    error,
    ...preview,
    label: preview.sources.size === 1 ? preview.sources.keys().next().value ?? '' : `${preview.sources.size} files`,
    pending,
    refreshing: whatIf.refreshing,
    stale,
  }

  const simulateMove = (path: string, targetZone: ZoneId) => setPreview({
    sources: new Map([[path, baseSummary.importsBySource.get(path) ?? []]]),
    targetZone,
  })
  const resetSimulation = () => setPreview(null)

  return (
    <>
      <ImportPaths
        onChange={setPreview}
        onSelectFilePath={openFile}
        simulation={activeSimulation}
        summary={activeSummary}
      />
      {(closure.refreshing || closure.failed) && (
        <p className="text-sm text-muted-foreground" role="status">{baseSummary.meta}</p>
      )}
      <RepositoryViewsSection {...viewProps} preview={simulated} summary={activeSummary} />
      <details className="group/section mt-6 text-sm">
        <summary className="flex cursor-pointer list-none items-center gap-2 py-2 font-medium text-muted-foreground hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring">
          <ChevronDown aria-hidden className="size-4 shrink-0 -rotate-90 group-open/section:rotate-0" />
          Dependency details and rule simulator
        </summary>
        <div className="mt-2 space-y-2">
          <ViewBoundariesLedgerRow
            activeSimulation={activeSimulation}
            onResetSimulation={resetSimulation}
            onSelectFilePath={openFile}
            onSimulateMove={simulateMove}
            projections={projections}
            summary={activeSummary}
            views={views}
          />
          <RuleSimulatorLedgerRow
            activeSimulation={activeSimulation}
            onReset={resetSimulation}
            onSelectFilePath={openFile}
            onSimulate={simulateMove}
            pending={pending}
            result={simulated ? result : null}
            summary={baseSummary}
            views={views}
          />
          <CoverageGapsLedgerRow onSelectFilePath={openFile} summary={activeSummary} />
          {repo.access.actor === 'Owner' && repo.vcs_backend === 'git' && (
            <p className="text-xs leading-5 text-muted-foreground">
              Edit views with <code>scope view</code> and publish with <code>scope push --main</code>.
            </p>
          )}
          <CiStrip className="text-xs text-muted-foreground">
            <span>{activeSummary.meta}</span>
            {activeSummary.languages.length > 0 && <span>{activeSummary.languages.join(', ')}</span>}
          </CiStrip>
        </div>
      </details>
    </>
  )
}

function ViewBoundariesLedgerRow({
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
  onSimulateMove: (path: string, targetZone: ZoneId) => void
  projections: ProjectionsPresentation | null
  summary: DependencyClosureSummary
  views: ReturnType<typeof useRepoViews>
}) {
  const brokenTone = summary.anyoneCrossingCount > 0 ? 'danger' : 'warning'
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
        <DependencyDialogButton label="Inspect">
          <ViewBoundariesDialogBody
            activeSimulation={activeSimulation}
            onResetSimulation={onResetSimulation}
            onSelectFilePath={onSelectFilePath}
            onSimulateMove={onSimulateMove}
            projections={projections}
            summary={summary}
            views={views}
          />
        </DependencyDialogButton>
      )}
      label="View boundaries"
      value={(
        <>
          <CiStatus variant={summary.crossingCount === 0 ? 'success' : 'neutral'}>
            {summary.healthyViewCount} / {summary.views.length} self-contained
          </CiStatus>
          {summary.crossingCount > 0 ? (
            <CiStatus variant={brokenTone}>{summary.crossingCount.toLocaleString()} broken</CiStatus>
          ) : (
            <span>{summary.edgeCount.toLocaleString()} {summary.edgeCount === 1 ? 'import' : 'imports'} checked</span>
          )}
          {divergentViews.length > 0 && (
            <CiStatus variant="warning">
              {divergentViews.length} {divergentViews.length === 1 ? 'view' : 'views'} diverge
            </CiStatus>
          )}
          {projectionFailed && <CiStatus variant="danger">Resolution failed</CiStatus>}
        </>
      )}
    >
      {summary.brokenViews.length > 0 && (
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
  summary,
  views,
}: {
  activeSimulation: ActiveDependencySimulation | null
  onReset: () => void
  onSelectFilePath: (path: string) => void
  onSimulate: (path: string, targetZone: ZoneId) => void
  pending: boolean
  result: ReturnType<typeof whatIfPresentation> | null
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
          {activeSimulation && (
            <Button className="h-7 px-2" onClick={onReset} size="sm" type="button" variant="ghost">Reset</Button>
          )}
          <DependencyDialogButton label="Simulate">
            <RuleSimulatorDialogBody
              error={activeSimulation?.error ?? null}
              initialMove={activeSimulation?.sources.size === 1
                ? { path: activeSimulation.label, targetZone: activeSimulation.targetZone }
                : null}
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
      value={activeSimulation ? (
        <>
          {pending ? (
            <span>{activeSimulation.refreshing ? 'Refreshing simulation…' : 'Simulating move…'}</span>
          ) : activeSimulation.error ? (
            <span className="text-danger-strong" role="alert">{activeSimulation.error}</span>
          ) : activeSimulation.stale ? (
            <CiStatus variant="warning">Preview out of date</CiStatus>
          ) : result?.kind === 'result' ? (
            <CiStatus variant={deltaVariant}>
              {result.crossings.before} → {result.crossings.after} broken
            </CiStatus>
          ) : null}
          <span
            className="max-w-full font-mono text-xs leading-5 text-foreground"
            title={activeSimulation.label}
          >
            {activeSimulation.label}
          </span>
          <span>→ {views.zoneName(activeSimulation.targetZone)}</span>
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
          <CiStatus variant={complete ? 'success' : 'neutral'}>
            {complete
              ? 'Complete'
              : gapCount > 0
                ? `${gapCount} ${gapCount === 1 ? 'gap' : 'gaps'}`
                : 'Partial'}
          </CiStatus>
          <span>{fileSummary}</span>
        </>
      )}
    />
  )
}

function DependencyDialogButton({
  children,
  label,
}: {
  children: ReactNode
  label: string
}) {
  return (
    <Dialog>
      <DialogTrigger asChild>
        <Button size="sm" type="button" variant="secondary">{label}</Button>
      </DialogTrigger>
      {children && <DialogContent className="max-w-[660px] grid-cols-1 wrap-anywhere">{children}</DialogContent>}
    </Dialog>
  )
}

function useDependencyReaderIdentity(repo: ReadableRepoSummary) {
  const { isLoaded, userId } = useAuth()
  const views = useRepoViews()
  const readsFullView = views.full !== null && views.mayRead(repo.access.view, views.full)
  return isLoaded && userId && repo.access.actor !== 'Public' && repo.lifecycle_state === 'Ready' && readsFullView
    ? { viewerId: userId }
    : null
}

export function useRepositoryDependencyClosure({ params, repo }: { params: RepoParams; repo: ReadableRepoSummary }) {
  const reader = useDependencyReaderIdentity(repo)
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
    reader,
    failed: resource.error !== null || resource.value?.status === 'Failed',
    refreshing: resource.refreshing || resource.value?.status === 'Updating' || resource.value?.status === 'Pending',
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
  move: VisibilityPreview | null
  params: RepoParams
  reader: { viewerId: string | null } | null
  repo: ReadableRepoSummary
}) {
  const views = useRepoViews()
  const { owner, repo: repoName } = params
  const identity = reader && move
    ? dependencyResourceKey(repo, reader.viewerId, 'what-if', move.targetZone, ...move.sources.keys())
    : null
  const load = useCallback((signal: AbortSignal) => {
    if (move === null) throw new Error('No visibility change was submitted.')
    return loadRepositoryDependencyWhatIf({
      data: {
        moves: [...move.sources.keys()].map((path) => ({ path, target_zone: move.targetZone })),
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
    pending: resource.status === 'loading' || resource.value?.status === 'Pending' || resource.value?.status === 'Updating',
    refreshing: resource.refreshing,
    result: resource.value ? whatIfPresentation(resource.value, views) : null,
  }
}
