import type { BadgeVariant } from '../../components/ui/badge'
import type {
  RepositoryDependencyCheckStatus,
  RepositoryDependencyProjectionsResponse,
  RepositoryDivergentResolutionResponse,
  RepositoryViewProjectionSummaryResponse,
  ViewId,
} from '../../api/types.generated'

type DivergenceSegment = { kind: 'text'; text: string } | { kind: 'path'; path: string }

export type ProjectionDivergencePart = DivergenceSegment & { key: string }

export type ProjectionDivergence = {
  key: string
  sourcePath: string
  parts: ProjectionDivergencePart[]
  summary: string
}

export type ProjectionViewRow = {
  viewId: ViewId
  viewName: string
  status: { label: string; variant: BadgeVariant }
  edgeCount: number
  gapCount: number
  counts: string | null
  error: string | null
  divergences: ProjectionDivergence[]
  divergenceSummary: string | null
}

export type ProjectionsPresentation =
  | { kind: 'loading' }
  | { kind: 'pending' }
  | { kind: 'empty' }
  | { kind: 'failed'; label: string }
  | { kind: 'views'; rows: ProjectionViewRow[]; meta: string; refreshFailed: boolean }

const UNAVAILABLE = 'View import resolution unavailable'

const statuses: Record<RepositoryDependencyCheckStatus, ProjectionViewRow['status']> = {
  Failed: { label: 'Failed', variant: 'danger' },
  Pending: { label: 'Pending', variant: 'neutral' },
  Ready: { label: 'Analyzed', variant: 'success' },
  Unsupported: { label: 'Unsupported', variant: 'neutral' },
  Updating: { label: 'Updating', variant: 'info' },
}

export function projectionsPresentation({
  response,
  refreshError,
  refreshing,
}: {
  response: RepositoryDependencyProjectionsResponse | null
  refreshError: string | null
  refreshing: boolean
}): ProjectionsPresentation {
  if (response?.status === 'Unsupported') return { kind: 'empty' }
  const failed = refreshError !== null || response?.status === 'Failed'
  const failureLabel = refreshError === null && response?.error ? response.error : UNAVAILABLE
  if (!response || response.projections.length === 0) {
    if (failed) return { kind: 'failed', label: failureLabel }
    if (!response) return { kind: 'loading' }
    return response.status === 'Ready' ? { kind: 'empty' } : { kind: 'pending' }
  }
  const updating = refreshing || response.status === 'Updating' || response.status === 'Pending'
  const commit = response.commit_oid ? ` main at ${response.commit_oid.slice(0, 7)}` : ' main'
  return {
    kind: 'views',
    meta: `${failed ? 'Update failed; showing' : updating ? 'Updating; showing' : 'Checked'}${commit}`,
    refreshFailed: failed,
    rows: response.projections.map(projectionViewRow),
  }
}

export function projectionViewRow(projection: RepositoryViewProjectionSummaryResponse): ProjectionViewRow {
  const analyzed = projection.status === 'Ready' || projection.status === 'Updating'
  const divergences = projection.divergent_resolutions.map(projectionDivergence)
  return {
    counts: analyzed
      ? `${plural(projection.edge_count, 'import')} · ${plural(projection.gap_count, 'gap')}`
      : null,
    divergenceSummary: divergenceSummary(divergences.length, analyzed, projection.comparison_available),
    divergences,
    edgeCount: projection.edge_count,
    error: projection.status === 'Failed' ? projection.error ?? 'Analysis failed' : null,
    gapCount: projection.gap_count,
    status: statuses[projection.status],
    viewId: projection.view_id,
    viewName: projection.view_name,
  }
}

export function projectionDivergence(divergence: RepositoryDivergentResolutionResponse): ProjectionDivergence {
  const parts = divergenceSegments(divergence).map((part, index) => ({ ...part, key: String(index) }))
  return {
    key: [divergence.source_path, divergence.full_target, divergence.projected_target, divergence.edge_kind].join('\0'),
    parts,
    sourcePath: divergence.source_path,
    summary: parts.map((part) => (part.kind === 'text' ? part.text : part.path)).join(''),
  }
}

function divergenceSegments({ full_target, projected_target }: RepositoryDivergentResolutionResponse): DivergenceSegment[] {
  const text = (value: string): DivergenceSegment => ({ kind: 'text', text: value })
  const path = (value: string): DivergenceSegment => ({ kind: 'path', path: value })
  if (full_target !== null && projected_target !== null) {
    return [text('resolves to '), path(projected_target), text(' instead of '), path(full_target)]
  }
  if (full_target !== null) return [text('loses resolution to '), path(full_target), text(' in this view')]
  if (projected_target !== null) return [text('resolves to '), path(projected_target), text(' only in this view')]
  return [text('resolves to nothing in either view')]
}

function divergenceSummary(count: number, analyzed: boolean, comparisonAvailable: boolean) {
  if (!analyzed) return null
  if (!comparisonAvailable) return 'Waiting for matching full-view analysis to compare resolutions'
  if (count === 0) return 'Every import resolves as in the full view'
  return `${plural(count, 'import')} ${count === 1 ? 'resolves' : 'resolve'} differently than in the full view`
}

function plural(count: number, noun: string) {
  return `${count} ${count === 1 ? noun : `${noun}s`}`
}
