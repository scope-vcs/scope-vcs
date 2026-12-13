import type {
  RepositoryDependencyFindingResponse,
  RepositoryVisibilityWhatIfResponse,
  ZoneId,
} from '../../api/types.generated'
import type { RepoViews } from '../../api/repo-views'
import {
  closurePresentation,
  type ClosurePresentation,
  type ClosureViews,
  type DependencyClosureSummary,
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
    afterSummary: ClosurePresentation
    summary: string
  }

export type VisibilityPreview = {
  sources: DependencyClosureSummary['importsBySource']
  targetZone: ZoneId
}

export type WhatIfDraft = { path: string; targetZone: ZoneId | null }

export function whatIfCandidatePaths(summary: DependencyClosureSummary) {
  return summary.candidatePaths
}

export function whatIfTargetZones(views: Pick<RepoViews, 'zones' | 'zoneName'>) {
  return views.zones.map((id) => ({ id, name: views.zoneName(id) }))
}

export function previewBoundarySummary(
  base: DependencyClosureSummary,
  simulated: DependencyClosureSummary | null,
): DependencyClosureSummary {
  return simulated?.commitOid === base.commitOid ? { ...simulated, meta: base.meta } : base
}

export function whatIfDraftMove({ path, targetZone }: WhatIfDraft) {
  const trimmed = path.trim()
  if (trimmed === '' || targetZone === null) return null
  return { path: trimmed, target_zone: targetZone }
}

export function whatIfPresentation(
  response: RepositoryVisibilityWhatIfResponse,
  views: ClosureViews,
): WhatIfPresentation {
  if (response.status === 'Unsupported') {
    return { kind: 'status', label: 'This repository has no analyzed files to simulate.', tone: 'muted' }
  }
  if (response.status === 'Failed') return { kind: 'status', label: response.error ?? 'Simulation failed', tone: 'error' }
  const detail = response.what_if
  if (!detail || response.status !== 'Ready') {
    return { kind: 'status', label: 'The dependency map is still being built. Try again shortly.', tone: 'muted' }
  }
  const crossings = whatIfCount(detail.before_crossing_count, detail.after_crossing_count)
  return {
    afterSummary: closurePresentation({
      refreshError: null,
      refreshing: false,
      response: { error: null, matrix: detail.after_matrix, status: 'Ready' },
      views,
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
