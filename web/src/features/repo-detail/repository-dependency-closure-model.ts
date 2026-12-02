import type {
  RepositoryDependencyFindingResponse,
  RepositoryViewClosureCellResponse,
  RepositoryViewClosureColumnResponse,
  RepositoryViewClosureMatrixResponse,
  ViewId,
} from '../../api/types.generated'

export type ClosureCellTone = 'anyone' | 'assigned' | 'safe' | 'empty'

export type ClosureCell = {
  key: string
  source: ViewId
  target: ViewId
  tone: ClosureCellTone
  text: string
  edgeCount: number
  exposedViews: ViewId[]
  samples: RepositoryDependencyFindingResponse[]
  hiddenSampleCount: number
}

export type ClosureRow = {
  view: RepositoryViewClosureColumnResponse
  cells: ClosureCell[]
}

export type ClosureMatrix = {
  columns: RepositoryViewClosureColumnResponse[]
  rows: ClosureRow[]
  summary: string
  meta: string
  crossingCount: number
  edgeCount: number
}

export type ClosurePresentation =
  | { kind: 'loading' }
  | { kind: 'pending' }
  | { kind: 'unsupported' }
  | { kind: 'empty' }
  | { kind: 'failed'; label: string }
  | { kind: 'matrix'; matrix: ClosureMatrix }

const UNAVAILABLE = 'View dependency map unavailable'

export function closurePresentation({
  response,
  refreshError,
  refreshing,
}: {
  response: RepositoryViewClosureMatrixResponse | null
  refreshError: string | null
  refreshing: boolean
}): ClosurePresentation {
  if (response?.status === 'Unsupported') return { kind: 'unsupported' }
  const failed = refreshError !== null || response?.status === 'Failed'
  const failureLabel = refreshError === null && response?.error ? response.error : UNAVAILABLE
  const detail = response?.matrix
  if (!detail) {
    if (failed) return { kind: 'failed', label: failureLabel }
    return response ? { kind: 'pending' } : { kind: 'loading' }
  }
  if (detail.total_confirmed_edges === 0) return failed ? { kind: 'failed', label: failureLabel } : { kind: 'empty' }

  const cells = new Map(detail.cells.map((cell) => [cellKey(cell.source_label, cell.target_label), cell]))
  const updating = refreshing || response.status === 'Updating' || response.status === 'Pending'
  return {
    kind: 'matrix',
    matrix: {
      columns: detail.views,
      crossingCount: detail.total_crossings,
      edgeCount: detail.total_confirmed_edges,
      meta: `${failed ? 'Update failed; showing' : updating ? 'Updating; showing' : 'Checked'} main at ${detail.commit_oid.slice(0, 7)}`,
      rows: detail.views.map((source) => ({
        cells: detail.views.map((target) => closureCell(source.id, target.id, cells.get(cellKey(source.id, target.id)))),
        view: source,
      })),
      summary: closureSummary(detail.total_crossings, detail.total_confirmed_edges),
    },
  }
}

export function selectedClosureCell(matrix: ClosureMatrix, key: string | null) {
  if (key === null) return null
  for (const row of matrix.rows) {
    const cell = row.cells.find((candidate) => candidate.key === key)
    if (cell) return isCrossing(cell) ? cell : null
  }
  return null
}

export function isCrossing(cell: ClosureCell) {
  return cell.tone === 'anyone' || cell.tone === 'assigned'
}

function closureCell(
  source: ViewId,
  target: ViewId,
  response: RepositoryViewClosureCellResponse | undefined,
): ClosureCell {
  const edgeCount = response?.edge_count ?? 0
  const samples = response?.crossing ? response.sample_edges : []
  return {
    edgeCount,
    exposedViews: response?.crossing ? response.exposed_views : [],
    hiddenSampleCount: response?.crossing ? Math.max(0, edgeCount - samples.length) : 0,
    key: cellKey(source, target),
    samples,
    source,
    target,
    text: edgeCount === 0 ? '—' : String(edgeCount),
    tone: cellTone(response),
  }
}

function cellTone(cell: RepositoryViewClosureCellResponse | undefined): ClosureCellTone {
  if (!cell || cell.edge_count === 0) return 'empty'
  if (!cell.crossing) return 'safe'
  return cell.severity === 'Anyone' ? 'anyone' : 'assigned'
}

function closureSummary(crossings: number, edges: number) {
  if (crossings === 0) {
    return `${edges} ${edges === 1 ? 'import' : 'imports'} checked; every imported file is visible to its importer's readers`
  }
  return `${crossings} of ${edges} ${edges === 1 ? 'import' : 'imports'} ${crossings === 1 ? 'reaches a file' : 'reach files'} some readers can't see`
}

function cellKey(source: ViewId, target: ViewId) {
  return `${source}\0${target}`
}
