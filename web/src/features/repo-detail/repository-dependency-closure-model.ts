import type {
  RepositoryDependencyFindingResponse,
  RepositoryDependencyGapResponse,
  RepositoryViewClosureCellResponse,
  RepositoryViewClosureMatrixResponse,
  ViewId,
} from '../../api/types.generated'

export type ViewBoundaryTone = 'anyone' | 'assigned'
export type ViewFlowTone = 'safe' | ViewBoundaryTone
export type ViewBoundaryFilter = 'all' | 'broken'

export type ViewBoundaryGroup = {
  key: string
  sourceViewId: ViewId
  sourceViewName: string
  targetViewId: ViewId
  targetViewName: string
  inherited: boolean
  edgeCount: number
  tone: ViewBoundaryTone
  exposedViews: ViewId[]
  samples: RepositoryDependencyFindingResponse[]
  hiddenSampleCount: number
}

export type ViewFlowItem = {
  viewId: ViewId
  viewName: string
  edgeCount: number
  broken: boolean
  tone: ViewFlowTone
}

export type ViewBoundaryRow = {
  viewId: ViewId
  viewName: string
  anyone: boolean
  fileCount: number
  selfEdgeCount: number
  brokenCount: number
  brokenTone: ViewBoundaryTone | null
  brokenGroups: ViewBoundaryGroup[]
  dependsOn: ViewFlowItem[]
  usedBy: ViewFlowItem[]
}

export type DependencyClosureSummary = {
  commitOid: string
  shortCommit: string
  meta: string
  analyzedFileCount: number
  unsupportedFileCount: number
  edgeCount: number
  crossingCount: number
  anyoneCrossingCount: number
  languages: string[]
  gaps: RepositoryDependencyGapResponse[]
  views: ViewBoundaryRow[]
  brokenViews: ViewBoundaryRow[]
  healthyViewCount: number
  brokenTargetPaths: string[]
  candidatePaths: string[]
}

export type ClosurePresentation =
  | { kind: 'loading' }
  | { kind: 'pending' }
  | { kind: 'unsupported' }
  | { kind: 'empty' }
  | { kind: 'failed'; label: string }
  | { kind: 'ready'; summary: DependencyClosureSummary }

const UNAVAILABLE = 'View dependency map unavailable'

const LANGUAGE_LABELS: Record<string, string> = {
  c: 'C',
  cpp: 'C++',
  csharp: 'C#',
  css: 'CSS',
  dockerfile: 'Dockerfile',
  go: 'Go',
  html: 'HTML',
  java: 'Java',
  javascript: 'JavaScript',
  json: 'JSON',
  jsx: 'JavaScript',
  kotlin: 'Kotlin',
  markdown: 'Markdown',
  php: 'PHP',
  python: 'Python',
  ruby: 'Ruby',
  rust: 'Rust',
  shell: 'Shell',
  sql: 'SQL',
  swift: 'Swift',
  toml: 'TOML',
  tsx: 'TypeScript',
  typescript: 'TypeScript',
  yaml: 'YAML',
}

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
  if (
    detail.total_confirmed_edges === 0
    && detail.analyzed_file_count === 0
    && detail.unsupported_file_count === 0
    && detail.gaps.length === 0
  ) {
    return failed ? { kind: 'failed', label: failureLabel } : { kind: 'empty' }
  }

  const namesById = new Map(detail.views.map((column) => [column.id, column.name]))
  const cellsBySource = new Map<ViewId, RepositoryViewClosureCellResponse[]>()
  const cellsByTarget = new Map<ViewId, RepositoryViewClosureCellResponse[]>()
  const crossingsByExposed = new Map<ViewId, RepositoryViewClosureCellResponse[]>()
  let anyoneCrossingCount = 0
  const brokenTargets = new Set<string>()
  const brokenSources = new Set<string>()

  for (const cell of detail.cells) {
    if (cell.edge_count === 0) continue
    pushGroup(cellsBySource, cell.source_label, cell)
    pushGroup(cellsByTarget, cell.target_label, cell)
    if (cell.crossing) {
      if (cell.severity === 'Anyone') anyoneCrossingCount += cell.edge_count
      for (const exposedView of cell.exposed_views) {
        pushGroup(crossingsByExposed, exposedView, cell)
      }
      for (const sample of cell.sample_edges) {
        brokenTargets.add(sample.target_path)
        brokenSources.add(sample.source_path)
      }
    }
  }

  const views = detail.views.map((column): ViewBoundaryRow => {
    const outgoing = cellsBySource.get(column.id) ?? []
    const incoming = cellsByTarget.get(column.id) ?? []
    const exposedCrossings = crossingsByExposed.get(column.id) ?? []
    let selfEdgeCount = 0
    const brokenGroups: ViewBoundaryGroup[] = []
    const dependsOnByKey = new Map<string, ViewFlowItem>()

    for (const cell of exposedCrossings) {
      const sourceName = namesById.get(cell.source_label) ?? cell.source_label
      const targetName = namesById.get(cell.target_label) ?? cell.target_label
      const tone: ViewBoundaryTone = cell.severity === 'Anyone' ? 'anyone' : 'assigned'
      brokenGroups.push({
        edgeCount: cell.edge_count,
        exposedViews: cell.exposed_views,
        hiddenSampleCount: Math.max(0, cell.edge_count - cell.sample_edges.length),
        inherited: cell.source_label !== column.id,
        key: `${cell.source_label}\0${cell.target_label}`,
        samples: cell.sample_edges,
        sourceViewId: cell.source_label,
        sourceViewName: sourceName,
        targetViewId: cell.target_label,
        targetViewName: targetName,
        tone,
      })
      mergeFlow(dependsOnByKey, {
        broken: true,
        edgeCount: cell.edge_count,
        tone: column.anyone ? 'anyone' : 'assigned',
        viewId: cell.target_label,
        viewName: targetName,
      })
    }

    for (const cell of outgoing) {
      if (cell.target_label === column.id && !cell.crossing) {
        selfEdgeCount += cell.edge_count
      }
    }

    for (const flow of column.safe_flows) {
      const targetName = namesById.get(flow.target_label) ?? flow.target_label
      mergeFlow(dependsOnByKey, {
        broken: false,
        edgeCount: flow.edge_count,
        tone: 'safe',
        viewId: flow.target_label,
        viewName: targetName,
      })
    }

    brokenGroups.sort(compareBrokenGroups)
    const dependsOn = [...dependsOnByKey.values()].sort(compareFlows)

    const usedBy = incoming
      .filter((cell) => cell.source_label !== column.id)
      .map((cell): ViewFlowItem => ({
        broken: cell.crossing,
        edgeCount: cell.edge_count,
        tone: cell.crossing ? (cell.severity === 'Anyone' ? 'anyone' : 'assigned') : 'safe',
        viewId: cell.source_label,
        viewName: namesById.get(cell.source_label) ?? cell.source_label,
      }))
      .sort(compareFlows)

    const brokenCount = column.broken_edge_count
    return {
      anyone: column.anyone,
      brokenCount,
      brokenGroups,
      brokenTone: brokenCount === 0 ? null : column.anyone ? 'anyone' : 'assigned',
      dependsOn,
      fileCount: column.file_count,
      selfEdgeCount,
      usedBy,
      viewId: column.id,
      viewName: column.name,
    }
  })

  const orderedViews = [...views].sort((left, right) => {
    const leftRank = left.brokenTone === 'anyone' ? 0 : left.brokenTone === 'assigned' ? 1 : 2
    const rightRank = right.brokenTone === 'anyone' ? 0 : right.brokenTone === 'assigned' ? 1 : 2
    if (leftRank !== rightRank) return leftRank - rightRank
    if (right.brokenCount !== left.brokenCount) return right.brokenCount - left.brokenCount
    return 0
  })

  const brokenViews = orderedViews.filter((view) => view.brokenCount > 0)
  const updating = refreshing || response.status === 'Updating' || response.status === 'Pending'
  const shortCommit = detail.commit_oid.slice(0, 7)
  const brokenTargetPaths = [...brokenTargets].sort((left, right) => left.localeCompare(right))
  const candidatePaths = [
    ...brokenTargetPaths,
    ...[...brokenSources].filter((path) => !brokenTargets.has(path)).sort((left, right) => left.localeCompare(right)),
  ]

  return {
    kind: 'ready',
    summary: {
      analyzedFileCount: detail.analyzed_file_count,
      anyoneCrossingCount,
      brokenTargetPaths,
      brokenViews,
      candidatePaths,
      commitOid: detail.commit_oid,
      crossingCount: detail.total_crossings,
      edgeCount: detail.total_confirmed_edges,
      gaps: detail.gaps,
      healthyViewCount: orderedViews.length - brokenViews.length,
      languages: formatLanguages(detail.languages),
      meta: `${failed ? 'Update failed; showing' : updating ? 'Updating; showing' : 'Checked'} main at ${shortCommit}`,
      shortCommit,
      unsupportedFileCount: detail.unsupported_file_count,
      views: orderedViews,
    },
  }
}

export function filterViewBoundaries(
  views: readonly ViewBoundaryRow[],
  query: string,
  filter: ViewBoundaryFilter,
) {
  const needle = query.trim().toLowerCase()
  return views.filter((view) => {
    if (filter === 'broken' && view.brokenCount === 0) return false
    if (needle === '') return true
    if (view.viewName.toLowerCase().includes(needle) || view.viewId.toLowerCase().includes(needle)) return true
    return view.brokenGroups.some((group) =>
      group.sourceViewName.toLowerCase().includes(needle)
      || group.targetViewName.toLowerCase().includes(needle)
      || group.samples.some((sample) =>
        sample.source_path.toLowerCase().includes(needle)
        || sample.target_path.toLowerCase().includes(needle),
      ),
    )
  })
}

export function filterCoverageGaps(
  gaps: readonly RepositoryDependencyGapResponse[],
  query: string,
) {
  const needle = query.trim().toLowerCase()
  if (needle === '') return gaps
  return gaps.filter((gap) =>
    gap.path.toLowerCase().includes(needle) || gap.reason.toLowerCase().includes(needle),
  )
}

export function formatLanguages(raw: readonly string[]) {
  const seen = new Set<string>()
  const labels: string[] = []
  for (const item of raw) {
    const label = formatLanguageName(item)
    if (seen.has(label)) continue
    seen.add(label)
    labels.push(label)
  }
  return labels.sort((left, right) => left.localeCompare(right))
}

function formatLanguageName(raw: string) {
  const normalized = raw.trim().toLowerCase()
  const mapped = LANGUAGE_LABELS[normalized]
  if (mapped) return mapped
  const first = normalized.charAt(0)
  return first === '' ? raw : first.toUpperCase() + normalized.slice(1)
}

function compareBrokenGroups(left: ViewBoundaryGroup, right: ViewBoundaryGroup) {
  if (left.inherited !== right.inherited) return left.inherited ? 1 : -1
  if (left.tone !== right.tone) return left.tone === 'anyone' ? -1 : 1
  if (right.edgeCount !== left.edgeCount) return right.edgeCount - left.edgeCount
  return left.targetViewName.localeCompare(right.targetViewName)
}

function compareFlows(left: ViewFlowItem, right: ViewFlowItem) {
  if (left.broken !== right.broken) return left.broken ? -1 : 1
  if (left.tone !== right.tone) {
    if (left.tone === 'anyone') return -1
    if (right.tone === 'anyone') return 1
  }
  if (right.edgeCount !== left.edgeCount) return right.edgeCount - left.edgeCount
  return left.viewName.localeCompare(right.viewName)
}

function mergeFlow(map: Map<string, ViewFlowItem>, item: ViewFlowItem) {
  const key = `${item.viewId}:${item.broken ? 'broken' : 'safe'}`
  const existing = map.get(key)
  if (!existing) {
    map.set(key, item)
    return
  }
  existing.edgeCount += item.edgeCount
  if (item.tone === 'anyone') existing.tone = 'anyone'
}

function pushGroup<K, V>(map: Map<K, V[]>, key: K, value: V) {
  const existing = map.get(key)
  if (existing) existing.push(value)
  else map.set(key, [value])
}
