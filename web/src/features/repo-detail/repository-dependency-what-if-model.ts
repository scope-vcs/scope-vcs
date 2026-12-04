import type {
  RepositoryDependencyFindingResponse,
  RepositoryVisibilityWhatIfResponse,
  ViewDefinition,
  ViewId,
} from '../../api/types.generated'
import {
  closurePresentation,
  type ClosureMatrix,
  type ClosurePresentation,
} from './repository-dependency-closure-model'

export type WhatIfCount = { before: number; after: number; delta: string; tone: 'better' | 'worse' | 'same' }

export type WhatIfPresentation =
  | { kind: 'status'; label: string; tone: 'muted' | 'error' }
  | {
    kind: 'result'
    crossings: WhatIfCount
    anyone: WhatIfCount
    introduced: RepositoryDependencyFindingResponse[]
    introducedCount: number
    resolved: RepositoryDependencyFindingResponse[]
    resolvedCount: number
    afterMatrix: ClosurePresentation
    summary: string
  }

export type WhatIfDraft = { path: string; targetView: ViewId | null }

export function whatIfCandidatePaths(matrix: ClosureMatrix) {
  const paths = new Set<string>()
  for (const row of matrix.rows) {
    for (const cell of row.cells) {
      for (const edge of cell.samples) {
        paths.add(edge.source_path)
        paths.add(edge.target_path)
      }
    }
  }
  return [...paths].sort((left, right) => left.localeCompare(right))
}

export function whatIfTargetViews(definitions: readonly ViewDefinition[]) {
  return definitions.map((definition) => ({ id: definition.id, name: definition.name }))
}

export function whatIfDraftMove({ path, targetView }: WhatIfDraft) {
  const trimmed = path.trim()
  if (trimmed === '' || targetView === null) return null
  return { path: trimmed, target_view: targetView }
}

export function whatIfPresentation(response: RepositoryVisibilityWhatIfResponse): WhatIfPresentation {
  if (response.status === 'Unsupported') {
    return { kind: 'status', label: 'This repository has no JS/TS files to simulate.', tone: 'muted' }
  }
  const detail = response.what_if
  if (!detail) {
    if (response.status === 'Failed') return { kind: 'status', label: response.error ?? 'Simulation failed', tone: 'error' }
    return { kind: 'status', label: 'The dependency map is still being built. Try again shortly.', tone: 'muted' }
  }
  const crossings = whatIfCount(detail.before_crossing_count, detail.after_crossing_count)
  return {
    afterMatrix: closurePresentation({
      refreshError: null,
      refreshing: false,
      response: { error: null, matrix: detail.after_matrix, status: 'Ready' },
    }),
    anyone: whatIfCount(detail.before_anyone_count, detail.after_anyone_count),
    crossings,
    introduced: detail.introduced_crossings,
    introducedCount: detail.introduced_crossing_count,
    kind: 'result',
    resolved: detail.resolved_crossings,
    resolvedCount: detail.resolved_crossing_count,
    summary: whatIfSummary(crossings),
  }
}

function whatIfCount(before: number, after: number): WhatIfCount {
  const change = after - before
  return {
    after,
    before,
    delta: change === 0 ? 'no change' : change > 0 ? `+${change}` : `−${-change}`,
    tone: change === 0 ? 'same' : change > 0 ? 'worse' : 'better',
  }
}

function whatIfSummary(crossings: WhatIfCount) {
  if (crossings.tone === 'same') return 'The number of imports reaching hidden files would not change'
  const count = Math.abs(crossings.after - crossings.before)
  const noun = count === 1 ? 'import' : 'imports'
  return `${count} ${crossings.tone === 'better' ? 'fewer' : 'more'} ${noun} would reach files some readers can't see`
}
