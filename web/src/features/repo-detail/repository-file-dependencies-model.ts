import type {
  RepositoryBlastRadiusResponse,
  RepositoryDependencyEdgeKind,
  RepositoryDependencyGapResponse,
  RepositoryDependencyNeighborResponse,
  RepositoryDependencyNodeKind,
  RepositoryDependencyReachabilityResponse,
  RepositoryDependencyRootKind,
  RepositoryFileDependencyMapResponse,
  RepositoryFileReachabilityStatus,
  RepositoryReachabilityProfile,
  RepositoryViewFileDependencyMapResponse,
} from '../../api/types.generated'

export type FileDependencyScope = 'repository' | 'view'

export type ViewFileDependencyResult =
  | { kind: 'map'; response: RepositoryViewFileDependencyMapResponse; status: RepositoryViewFileDependencyMapResponse['status'] }
  | { kind: 'absent'; status: 'Ready' }

type FileDependencyResponse = Pick<RepositoryFileDependencyMapResponse, 'error' | 'file' | 'status'>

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
  emptyImports: string
  emptyImportedBy: string
  blastRadius: { groups: BlastRadiusGroup[]; note: string }
  coverage: { label: string; analyzed: boolean }
  gaps: RepositoryDependencyGapResponse[]
  meta: string | null
}

export type FileDependencyPresentation =
  | { kind: 'loading' }
  | { kind: 'status'; label: string; tone: 'muted' | 'error' }
  | { kind: 'map'; map: FileDependencyMap }

export type WitnessStep = { kind: 'file'; path: string } | { kind: 'elided'; count: number }

export type FileReachability =
  | { kind: 'loading' }
  | { kind: 'status'; label: string; tone: 'muted' | 'error' }
  | {
    kind: 'entry'
    status: RepositoryFileReachabilityStatus
    label: string
    root: { path: string; label: string } | null
    witness: WitnessStep[]
    reasons: string[]
    meta: string | null
  }

export const reachabilityProfiles: { value: RepositoryReachabilityProfile; label: string }[] = [
  { label: 'All roots', value: 'All' },
  { label: 'Production', value: 'Production' },
]

const reachabilityLabels: Record<RepositoryFileReachabilityStatus, string> = {
  NoKnownReferences: 'No known references',
  Reachable: 'Reachable',
  UnknownDueToGaps: 'Unknown due to gaps',
}

const rootKindLabels: Record<RepositoryDependencyRootKind, string> = {
  Configured: 'Configured root',
  FrameworkRoute: 'Framework route',
  PackageEntry: 'Package entry',
  Script: 'Script',
  Test: 'Test',
  Workflow: 'Workflow',
}

const WITNESS_HEAD = 1
const WITNESS_TAIL = 2

const edgeLabels: Record<RepositoryDependencyEdgeKind, string> = {
  BuildDependency: 'build dependency',
  ConfigReference: 'config reference',
  CrateReference: 'crate reference',
  Dependency: 'dependency',
  DevDependency: 'dev dependency',
  DynamicImport: 'dynamic import',
  ExternCrate: 'extern crate',
  Import: 'import',
  Include: 'include',
  Module: 'module',
  PackageMember: 'package member',
  PackageRoot: 'package root',
  ReExport: 're-export',
  Require: 'require',
  SideEffectImport: 'side-effect import',
  TestCrateReference: 'test crate reference',
  TestExternCrate: 'test extern crate',
  TestInclude: 'test include',
  TestModule: 'test module',
  TypeImport: 'type import',
  TypeReExport: 'type re-export',
}

const kindOrder: Record<RepositoryDependencyNodeKind, number> = { File: 0, Package: 1, External: 2 }

const scopeLabels: Record<FileDependencyScope, {
  emptyBlastRadius: (hops: string) => string
  emptyImportedBy: string
  emptyImports: string
  unsupported: string
}> = {
  repository: {
    emptyBlastRadius: (hops) => `No files depend on this file ${hops}.`,
    emptyImportedBy: 'No files import this file.',
    emptyImports: 'Imports nothing.',
    unsupported: 'This repository has no JS/TS files to map.',
  },
  view: {
    emptyBlastRadius: () => 'No affected files in this view.',
    emptyImportedBy: 'No known dependents in this view.',
    emptyImports: 'No imports in this view.',
    unsupported: 'This view has no files to map.',
  },
}

const absentFileLabel = 'This file is not in the dependency map.'

export function viewFileDependencyPresentation({
  result,
  refreshError,
  refreshing,
}: {
  result: ViewFileDependencyResult | null
  refreshError: string | null
  refreshing: boolean
}): FileDependencyPresentation {
  if (result?.kind === 'absent') return { kind: 'status', label: absentFileLabel, tone: 'muted' }
  return fileDependencyPresentation({ refreshError, refreshing, response: result?.response ?? null, scope: 'view' })
}

export function fileDependencyPresentation({
  response,
  refreshError,
  refreshing,
  scope = 'repository',
}: {
  response: FileDependencyResponse | null
  refreshError: string | null
  refreshing: boolean
  scope?: FileDependencyScope
}): FileDependencyPresentation {
  const labels = scopeLabels[scope]
  const failed = refreshError !== null || response?.status === 'Failed'
  const failureLabel = refreshError === null && response?.error ? response.error : 'Dependencies unavailable'
  if (response?.status === 'Unsupported') {
    return { kind: 'status', label: labels.unsupported, tone: 'muted' }
  }
  const file = response?.file
  if (!file) {
    if (failed) return { kind: 'status', label: failureLabel, tone: 'error' }
    if (!response) return { kind: 'loading' }
    return response.status === 'Ready'
      ? { kind: 'status', label: absentFileLabel, tone: 'muted' }
      : { kind: 'status', label: 'Mapping dependencies on main…', tone: 'muted' }
  }
  const updating = refreshing || response.status === 'Updating' || response.status === 'Pending'
  return {
    kind: 'map',
    map: {
      blastRadius: blastRadius(file.blast_radius, labels.emptyBlastRadius),
      coverage: file.coverage === 'Analyzed'
        ? { analyzed: true, label: file.language ? `${file.language} analyzed` : 'Analyzed' }
        : { analyzed: false, label: 'Not analyzed' },
      emptyImportedBy: labels.emptyImportedBy,
      emptyImports: labels.emptyImports,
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

function blastRadius(radius: RepositoryBlastRadiusResponse, emptyNote: (hops: string) => string) {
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
    ? emptyNote(hops)
    : radius.truncated
      ? `Showing ${shown} of ${total} affected files ${hops}.`
      : `${total} ${total === 1 ? 'file' : 'files'} affected ${hops}.`
  return { groups: [...groups.values()].sort((left, right) => left.depth - right.depth), note }
}

function depthLabel(depth: number) {
  return depth === 1 ? 'Direct (depth 1)' : `Depth ${depth}`
}

export function fileReachabilityPresentation({
  path,
  refreshError,
  refreshing,
  response,
}: {
  path: string
  refreshError: string | null
  refreshing: boolean
  response: RepositoryDependencyReachabilityResponse | null
}): FileReachability | null {
  if (response?.status === 'Unsupported') return null
  const failed = refreshError !== null || response?.status === 'Failed'
  const detail = response?.reachability
  if (!detail) {
    if (failed) return { kind: 'status', label: 'Reachability unavailable', tone: 'error' }
    return response ? { kind: 'status', label: 'Finding entry roots…', tone: 'muted' } : { kind: 'loading' }
  }
  const entry = detail.entries.find((candidate) => candidate.path === path)
  if (!entry) return { kind: 'status', label: 'This file is not in the reachability map.', tone: 'muted' }
  const updating = refreshing || response.status === 'Updating' || response.status === 'Pending'
  const reachable = entry.status === 'Reachable'
  return {
    kind: 'entry',
    label: reachabilityLabels[entry.status],
    meta: failed ? 'Update failed; showing earlier reachability' : updating ? 'Updating…' : null,
    reasons: entry.status === 'UnknownDueToGaps' ? entry.reasons.map(sentenceCase) : [],
    root: reachable && entry.root
      ? { label: `${rootKindLabels[entry.root.kind]} from ${entry.root.source}`, path: entry.root.path }
      : null,
    status: entry.status,
    witness: reachable ? conciseWitness(entry.witness_path, entry.witness_omitted_count) : [],
  }
}

export function conciseWitness(path: string[], omittedCount: number): WitnessStep[] {
  if (omittedCount === 0 && path.length <= WITNESS_HEAD + WITNESS_TAIL + 1) {
    return path.map((step) => ({ kind: 'file', path: step }))
  }
  return [
    ...path.slice(0, WITNESS_HEAD).map((step) => ({ kind: 'file' as const, path: step })),
    { count: path.length - WITNESS_HEAD - WITNESS_TAIL + omittedCount, kind: 'elided' },
    ...path.slice(-WITNESS_TAIL).map((step) => ({ kind: 'file' as const, path: step })),
  ]
}

function sentenceCase(text: string) {
  return text.charAt(0).toUpperCase() + text.slice(1)
}
