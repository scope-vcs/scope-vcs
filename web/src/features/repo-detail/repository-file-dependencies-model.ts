import type {
  RepositoryBlastRadiusResponse,
  RepositoryDependencyEdgeKind,
  RepositoryDependencyGapResponse,
  RepositoryDependencyNeighborResponse,
  RepositoryDependencyNodeKind,
  RepositoryFileDependencyMapResponse,
} from '../../api/types.generated'

export type FileDependencyNeighbor = {
  key: string
  kind: RepositoryDependencyNodeKind
  edges: string
  inferred: boolean
}

export type BlastRadiusGroup = {
  depth: number
  label: string
  files: { key: string; inferred: boolean }[]
}

export type FileDependencyMap = {
  imports: FileDependencyNeighbor[]
  importedBy: FileDependencyNeighbor[]
  blastRadius: { groups: BlastRadiusGroup[]; note: string }
  coverage: { label: string; analyzed: boolean }
  gaps: RepositoryDependencyGapResponse[]
  meta: string | null
}

export type FileDependencyPresentation =
  | { kind: 'loading' }
  | { kind: 'status'; label: string; tone: 'muted' | 'error' }
  | { kind: 'map'; map: FileDependencyMap }

const edgeLabels: Record<RepositoryDependencyEdgeKind, string> = {
  DynamicImport: 'dynamic import',
  Import: 'import',
  ReExport: 're-export',
  Require: 'require',
  SideEffectImport: 'side-effect import',
  TypeImport: 'type import',
  TypeReExport: 'type re-export',
}

const kindOrder: Record<RepositoryDependencyNodeKind, number> = { File: 0, Package: 1, External: 2 }

export function fileDependencyPresentation({
  response,
  refreshError,
  refreshing,
}: {
  response: RepositoryFileDependencyMapResponse | null
  refreshError: string | null
  refreshing: boolean
}): FileDependencyPresentation {
  const failed = refreshError !== null || response?.status === 'Failed'
  const failureLabel = refreshError === null && response?.error ? response.error : 'Dependencies unavailable'
  if (response?.status === 'Unsupported') {
    return { kind: 'status', label: 'This repository has no JS/TS files to map.', tone: 'muted' }
  }
  const file = response?.file
  if (!file) {
    if (failed) return { kind: 'status', label: failureLabel, tone: 'error' }
    if (!response) return { kind: 'loading' }
    return response.status === 'Ready'
      ? { kind: 'status', label: 'This file is not in the dependency map.', tone: 'muted' }
      : { kind: 'status', label: 'Mapping dependencies on main…', tone: 'muted' }
  }
  const updating = refreshing || response.status === 'Updating' || response.status === 'Pending'
  return {
    kind: 'map',
    map: {
      blastRadius: blastRadius(file.blast_radius),
      coverage: file.coverage === 'Analyzed'
        ? { analyzed: true, label: file.language ? `${file.language} analyzed` : 'Analyzed' }
        : { analyzed: false, label: 'Not analyzed' },
      gaps: file.gaps,
      importedBy: groupNeighbors(file.direct_dependents),
      imports: groupNeighbors(file.direct_dependencies),
      meta: failed ? 'Update failed; showing an earlier map' : updating ? 'Updating…' : null,
    },
  }
}

export function fileDependencyCounts(presentation: FileDependencyPresentation) {
  return presentation.kind === 'map'
    ? { importedBy: presentation.map.importedBy.length, imports: presentation.map.imports.length }
    : null
}

function groupNeighbors(neighbors: RepositoryDependencyNeighborResponse[]): FileDependencyNeighbor[] {
  const byKey = new Map<string, { neighbor: RepositoryDependencyNeighborResponse; kinds: Set<string>; inferred: boolean }>()
  for (const neighbor of neighbors) {
    const id = `${neighbor.node_kind}\0${neighbor.key}`
    const entry = byKey.get(id) ?? { inferred: true, kinds: new Set<string>(), neighbor }
    entry.kinds.add(edgeLabels[neighbor.edge_kind])
    entry.inferred &&= neighbor.precision === 'Heuristic'
    byKey.set(id, entry)
  }
  return [...byKey.values()]
    .map(({ inferred, kinds, neighbor }) => ({
      edges: [...kinds].join(', '),
      inferred,
      key: neighbor.key,
      kind: neighbor.node_kind,
    }))
    .sort((left, right) => kindOrder[left.kind] - kindOrder[right.kind] || left.key.localeCompare(right.key))
}

function blastRadius(radius: RepositoryBlastRadiusResponse) {
  const groups = new Map<number, BlastRadiusGroup>()
  for (const entry of radius.entries) {
    if (entry.node_kind !== 'File') continue
    const group = groups.get(entry.depth) ?? { depth: entry.depth, files: [], label: depthLabel(entry.depth) }
    group.files.push({ inferred: entry.via_precision === 'Heuristic', key: entry.key })
    groups.set(entry.depth, group)
  }
  const shown = radius.entries.length
  const total = radius.total_visited
  const hops = `within ${radius.max_depth} ${radius.max_depth === 1 ? 'hop' : 'hops'}`
  const note = total === 0
    ? `No files depend on this file ${hops}.`
    : radius.truncated
      ? `Showing ${shown} of ${total} affected files ${hops}.`
      : `${total} ${total === 1 ? 'file' : 'files'} affected ${hops}.`
  return { groups: [...groups.values()].sort((left, right) => left.depth - right.depth), note }
}

function depthLabel(depth: number) {
  return depth === 1 ? 'Direct (depth 1)' : `Depth ${depth}`
}
