import type {
  RepositoryDependencyFindingResponse,
  RepositoryRequestDependencyDiffResponse,
} from '../../api/types.generated'

export type RequestDependencyDiffPresentation =
  | { kind: 'hidden' }
  | { kind: 'failed'; label: string }
  | {
    kind: 'diff'
    edges: string
    newCrossings: RepositoryDependencyFindingResponse[]
    resolvedCrossings: RepositoryDependencyFindingResponse[]
    unreferencedFiles: string[]
    highlights: { label: string; tone: 'danger' | 'success' | 'muted' }[]
    meta: string | null
  }

export function requestDependencyDiffPresentation({
  refreshError,
  refreshing,
  response,
}: {
  refreshError: string | null
  refreshing: boolean
  response: RepositoryRequestDependencyDiffResponse | null
}): RequestDependencyDiffPresentation {
  if (!response || response.status === 'Pending' || response.status === 'Unsupported') return { kind: 'hidden' }
  const failed = refreshError !== null || response.status === 'Failed'
  const diff = response.diff
  if (!diff) {
    return failed
      ? { kind: 'failed', label: refreshError === null && response.error ? response.error : 'Dependency changes unavailable' }
      : { kind: 'hidden' }
  }
  const unchanged = diff.added_edge_count === 0 && diff.removed_edge_count === 0
    && diff.new_crossings.length === 0 && diff.resolved_crossings.length === 0
    && diff.newly_unreferenced_files.length === 0
  if (unchanged) return { kind: 'hidden' }
  return {
    edges: `+${diff.added_edge_count} / −${diff.removed_edge_count} ${diff.added_edge_count + diff.removed_edge_count === 1 ? 'edge' : 'edges'}`,
    highlights: highlights(diff.new_crossings.length, diff.resolved_crossings.length, diff.newly_unreferenced_files.length),
    kind: 'diff',
    meta: failed
      ? 'Update failed; showing earlier dependency changes'
      : refreshing || response.status === 'Updating' ? 'Updating…' : null,
    newCrossings: diff.new_crossings,
    resolvedCrossings: diff.resolved_crossings,
    unreferencedFiles: diff.newly_unreferenced_files,
  }
}

function highlights(introduced: number, resolved: number, unreferenced: number) {
  const items: { label: string; tone: 'danger' | 'success' | 'muted' }[] = []
  if (introduced > 0) items.push({ label: `${introduced} new ${introduced === 1 ? 'crossing' : 'crossings'}`, tone: 'danger' })
  if (resolved > 0) items.push({ label: `${resolved} resolved`, tone: 'success' })
  if (unreferenced > 0) {
    items.push({ label: `${unreferenced} ${unreferenced === 1 ? 'file' : 'files'} with no known references`, tone: 'muted' })
  }
  return items
}
