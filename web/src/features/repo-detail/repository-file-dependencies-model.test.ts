import assert from 'node:assert/strict'
import test from 'node:test'
import type {
  RepositoryDependencyNeighborResponse,
  RepositoryDependencyReachabilityResponse,
  RepositoryFileDependencyMapResponse,
  RepositoryFileReachabilityEntryResponse,
  RepositoryViewFileDependencyMapResponse,
} from '../../api/types.generated'
import {
  conciseWitness,
  fileDependencyCounts,
  fileDependencyPresentation,
  fileReachabilityPresentation,
  viewFileDependencyPresentation,
} from './repository-file-dependencies-model'

type Detail = NonNullable<RepositoryFileDependencyMapResponse['file']>

function neighbor(
  key: string,
  node_kind: RepositoryDependencyNeighborResponse['node_kind'],
  edge_kind: RepositoryDependencyNeighborResponse['edge_kind'] = 'Import',
  precision: RepositoryDependencyNeighborResponse['precision'] = 'Confirmed',
): RepositoryDependencyNeighborResponse {
  return { coverage: 'Analyzed', edge_kind, key, language: null, node_kind, precision }
}

const detail: Detail = {
  blast_radius: {
    entries: [
      { depth: 2, key: 'src/app.ts', node_kind: 'File', via_precision: 'Heuristic' },
      { depth: 1, key: 'src/routes.ts', node_kind: 'File', via_precision: 'Confirmed' },
      { depth: 1, key: 'src/server.ts', node_kind: 'File', via_precision: 'Confirmed' },
    ],
    max_depth: 3,
    total_visited: 5,
    truncated: true,
  },
  coverage: 'Analyzed',
  direct_dependencies: [
    neighbor('react', 'Package'),
    neighbor('src/types.ts', 'File', 'TypeImport'),
    neighbor('src/types.ts', 'File', 'ReExport'),
    neighbor('https://cdn.example.com/x.js', 'External', 'DynamicImport'),
    neighbor('src/db.ts', 'File', 'Require', 'Heuristic'),
  ],
  direct_dependents: [neighbor('src/server.ts', 'File'), neighbor('src/routes.ts', 'File')],
  gaps: [{ path: 'src/auth.ts', reason: 'variable import target' }],
  language: 'TypeScript',
  path: 'src/auth.ts',
}

function present(
  response: Partial<RepositoryFileDependencyMapResponse> | null,
  { refreshError = null, refreshing = false }: { refreshError?: string | null; refreshing?: boolean } = {},
) {
  return fileDependencyPresentation({
    refreshError,
    refreshing,
    response: response && { commit_oid: 'a71c9f2', error: null, file: detail, status: 'Ready', ...response },
  })
}

function mapOf(presentation: ReturnType<typeof present>) {
  assert.equal(presentation.kind, 'map')
  return presentation.map
}

test('imports list repo files before packages and externals, merging edge kinds per target', () => {
  const map = mapOf(present({}))
  assert.deepEqual(
    map.imports.map(({ edges, inferred, key, kind }) => [kind, key, edges, inferred]),
    [
      ['File', 'src/db.ts', 'require', true],
      ['File', 'src/types.ts', 'type import, re-export', false],
      ['Package', 'react', 'import', false],
      ['External', 'https://cdn.example.com/x.js', 'dynamic import', false],
    ],
  )
  assert.deepEqual(map.importedBy.map(({ key }) => key), ['src/routes.ts', 'src/server.ts'])
  assert.deepEqual(fileDependencyCounts(present({})), { importedBy: 2, imports: 4 })
  assert.deepEqual(map.coverage, { analyzed: true, label: 'TypeScript analyzed' })
  assert.equal(map.meta, null)
})

test('blast radius groups dependents by hop depth and reports truncation at the cap', () => {
  const { blastRadius } = mapOf(present({}))
  assert.deepEqual(
    blastRadius.groups.map(({ depth, files }) => [depth, files.map(({ inferred, key }) => `${key}${inferred ? '?' : ''}`)]),
    [[1, ['src/routes.ts', 'src/server.ts']], [2, ['src/app.ts?']]],
  )
  assert.equal(blastRadius.note, 'Showing 3 of 5 affected files within 3 hops.')

  const untruncated = mapOf(present({
    file: { ...detail, blast_radius: { ...detail.blast_radius, total_visited: 3, truncated: false } },
  }))
  assert.equal(untruncated.blastRadius.note, '3 files affected within 3 hops.')
  const isolated = mapOf(present({
    file: { ...detail, blast_radius: { entries: [], max_depth: 1, total_visited: 0, truncated: false } },
  }))
  assert.equal(isolated.blastRadius.note, 'No files depend on this file within 1 hop.')
})

test('responses without a file map explain why', () => {
  assert.deepEqual(present(null), { kind: 'loading' })
  assert.deepEqual(present({ file: null }), { kind: 'status', label: 'This file is not in the dependency map.', tone: 'muted' })
  assert.deepEqual(present({ file: null, status: 'Pending' }), { kind: 'status', label: 'Mapping dependencies on main…', tone: 'muted' })
  assert.deepEqual(present({ file: null, status: 'Unsupported' }).kind, 'status')
  assert.deepEqual(
    present({ error: 'graph build failed', file: null, status: 'Failed' }),
    { kind: 'status', label: 'graph build failed', tone: 'error' },
  )
  assert.equal(fileDependencyCounts(present(null)), null)
})

test('a stale map stays visible while it refreshes or after a refresh fails', () => {
  assert.equal(mapOf(present({ status: 'Updating' })).meta, 'Updating…')
  assert.equal(mapOf(present({}, { refreshError: 'Network down' })).meta, 'Update failed; showing an earlier map')
  assert.deepEqual(mapOf(present({ file: { ...detail, coverage: 'Unsupported' } })).coverage, { analyzed: false, label: 'Not analyzed' })
})

function presentInView(
  response: Partial<RepositoryViewFileDependencyMapResponse>,
  { refreshError = null, refreshing = false }: { refreshError?: string | null; refreshing?: boolean } = {},
) {
  const full: RepositoryViewFileDependencyMapResponse = {
    error: null,
    file: detail,
    status: 'Ready',
    view: 'partners',
    ...response,
  }
  return viewFileDependencyPresentation({
    refreshError,
    refreshing,
    result: { kind: 'map', response: full, status: full.status },
  })
}

function viewMapOf(presentation: ReturnType<typeof presentInView>) {
  assert.equal(presentation.kind, 'map')
  return presentation.map
}

test('a view map lists visible imports and a bounded blast radius', () => {
  const map = viewMapOf(presentInView({}))
  assert.deepEqual(map.imports.map(({ key }) => key), ['src/db.ts', 'src/types.ts', 'react', 'https://cdn.example.com/x.js'])
  assert.deepEqual(map.importedBy.map(({ key }) => key), ['src/routes.ts', 'src/server.ts'])
  assert.deepEqual(
    map.blastRadius.groups.map(({ depth, files }) => [depth, files.map(({ key }) => key)]),
    [[1, ['src/routes.ts', 'src/server.ts']], [2, ['src/app.ts']]],
  )
  assert.equal(map.blastRadius.note, 'Showing 3 of 5 affected files within 3 hops.')
})

test('an isolated file in a view never claims it is unused', () => {
  const map = viewMapOf(presentInView({
    file: {
      ...detail,
      blast_radius: { entries: [], max_depth: 3, total_visited: 0, truncated: false },
      direct_dependencies: [],
      direct_dependents: [],
    },
  }))
  assert.equal(map.emptyImportedBy, 'No known dependents in this view.')
  assert.equal(map.emptyImports, 'No imports in this view.')
  assert.equal(map.blastRadius.note, 'No affected files in this view.')
  assert.doesNotMatch(JSON.stringify(map), /unused|dead|reachab|no known references|no files/i)
})

test('a file absent from the view map reads as unmapped and pending views wait quietly', () => {
  assert.deepEqual(
    viewFileDependencyPresentation({ refreshError: null, refreshing: false, result: { kind: 'absent', status: 'Ready' } }),
    { kind: 'status', label: 'This file is not in the dependency map.', tone: 'muted' },
  )
  assert.deepEqual(
    viewFileDependencyPresentation({ refreshError: null, refreshing: false, result: null }),
    { kind: 'loading' },
  )
  assert.deepEqual(presentInView({ file: null, status: 'Pending' }), { kind: 'status', label: 'Mapping dependencies on main…', tone: 'muted' })
  assert.deepEqual(presentInView({ file: null, status: 'Unsupported' }), { kind: 'status', label: 'This view has no files to map.', tone: 'muted' })
})

test('the full repository map keeps its repository-wide empty wording', () => {
  const map = mapOf(present({ file: { ...detail, direct_dependencies: [], direct_dependents: [] } }))
  assert.equal(map.emptyImportedBy, 'No files import this file.')
  assert.equal(map.emptyImports, 'Imports nothing.')
})

function reachabilityEntry(entry: Partial<RepositoryFileReachabilityEntryResponse>): RepositoryFileReachabilityEntryResponse {
  return {
    excluded_generated_or_vendored: false,
    path: 'src/auth.ts',
    reasons: [],
    root: null,
    status: 'NoKnownReferences',
    witness_omitted_count: 0,
    witness_path: [],
    ...entry,
  }
}

function reach(
  entries: RepositoryFileReachabilityEntryResponse[] | null,
  {
    refreshError = null,
    refreshing = false,
    status = 'Ready',
  }: { refreshError?: string | null; refreshing?: boolean; status?: RepositoryDependencyReachabilityResponse['status'] } = {},
) {
  return fileReachabilityPresentation({
    path: 'src/auth.ts',
    refreshError,
    refreshing,
    response: {
      error: null,
      reachability: entries && {
        commit_oid: 'a71c9f2',
        entries,
        no_known_references_count: 0,
        profile: 'All',
        reachable_count: 0,
        roots: [],
        unknown_count: 0,
      },
      status,
    },
  })
}

test('a reachable file names its root and a clickable witness path', () => {
  const presentation = reach([reachabilityEntry({
    root: { kind: 'PackageEntry', path: 'src/index.ts', source: 'package.json main' },
    status: 'Reachable',
    witness_path: ['src/index.ts', 'src/server.ts', 'src/auth.ts'],
  })])
  assert.deepEqual(presentation, {
    kind: 'entry',
    label: 'Reachable',
    meta: null,
    reasons: [],
    root: { label: 'Package entry from package.json main', path: 'src/index.ts' },
    status: 'Reachable',
    witness: [
      { kind: 'file', path: 'src/index.ts' },
      { kind: 'file', path: 'src/server.ts' },
      { kind: 'file', path: 'src/auth.ts' },
    ],
  })
})

test('long witness paths keep the root and the last two hops', () => {
  assert.deepEqual(conciseWitness(['a', 'b', 'c', 'd', 'e', 'f'], 0), [
    { kind: 'file', path: 'a' },
    { count: 3, kind: 'elided' },
    { kind: 'file', path: 'e' },
    { kind: 'file', path: 'f' },
  ])
  assert.equal(conciseWitness(['a', 'b', 'c', 'd'], 0).length, 4)
})

test('a truncated witness counts every hop the server omitted', () => {
  assert.deepEqual(conciseWitness(['a', 'v', 'w', 'x', 'y', 'z'], 94), [
    { kind: 'file', path: 'a' },
    { count: 97, kind: 'elided' },
    { kind: 'file', path: 'y' },
    { kind: 'file', path: 'z' },
  ])
})

test('unreferenced and unknown files use neutral wording and list gap reasons', () => {
  const unreferenced = reach([reachabilityEntry({ reasons: ['ignored'], status: 'NoKnownReferences' })])
  assert.equal(unreferenced?.kind === 'entry' && unreferenced.label, 'No known references')
  assert.deepEqual(unreferenced?.kind === 'entry' && unreferenced.reasons, [])

  const unknown = reach([reachabilityEntry({
    excluded_generated_or_vendored: true,
    reasons: ['generated or vendored file excluded', 'no entry roots detected for this profile'],
    status: 'UnknownDueToGaps',
  })])
  assert.equal(unknown?.kind === 'entry' && unknown.label, 'Unknown due to gaps')
  assert.deepEqual(unknown?.kind === 'entry' && unknown.reasons, [
    'Generated or vendored file excluded',
    'No entry roots detected for this profile',
  ])
  for (const presentation of [unreferenced, unknown]) {
    assert.doesNotMatch(JSON.stringify(presentation), /unused|dead/i)
  }
})

test('reachability states without an entry explain themselves', () => {
  assert.equal(reach(null, { status: 'Unsupported' }), null)
  assert.deepEqual(reach(null, { status: 'Pending' }), { kind: 'status', label: 'Finding entry roots…', tone: 'muted' })
  assert.deepEqual(reach(null, { status: 'Failed' }), { kind: 'status', label: 'Reachability unavailable', tone: 'error' })
  assert.deepEqual(reach([]), { kind: 'status', label: 'This file is not in the reachability map.', tone: 'muted' })
  assert.deepEqual(
    fileReachabilityPresentation({ path: 'src/auth.ts', refreshError: null, refreshing: false, response: null }),
    { kind: 'loading' },
  )
  const stale = reach([reachabilityEntry({})], { refreshError: 'Network down' })
  assert.equal(stale?.kind === 'entry' && stale.meta, 'Update failed; showing earlier reachability')
  const updating = reach([reachabilityEntry({})], { status: 'Updating' })
  assert.equal(updating?.kind === 'entry' && updating.meta, 'Updating…')
})
