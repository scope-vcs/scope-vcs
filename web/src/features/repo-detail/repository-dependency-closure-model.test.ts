import assert from 'node:assert/strict'
import test from 'node:test'
import type {
  RepositoryViewClosureCellResponse,
  RepositoryViewClosureMatrixResponse,
} from '../../api/types.generated'
import { repoViews } from '../../api/repo-views'
import {
  closurePresentation,
  filterCoverageGaps,
  filterViewBoundaries,
} from './repository-dependency-closure-model'

type Detail = NonNullable<RepositoryViewClosureMatrixResponse['matrix']>

function cell(
  source_label: string,
  target_label: string,
  edge_count: number,
  severity: RepositoryViewClosureCellResponse['severity'] = null,
  exposed_views: string[] = severity !== null ? [source_label] : [],
): RepositoryViewClosureCellResponse {
  const crossing = severity !== null
  return {
    crossing,
    edge_count,
    exposed_views,
    sample_edges: crossing
      ? [{
          exposed_views,
          severity,
          source_label,
          source_path: `${source_label}/app.ts`,
          target_label,
          target_path: `${target_label}/secret.ts`,
        }]
      : [],
    severity,
    source_label,
    target_label,
  }
}

const detail: Detail = {
  analyzed_file_count: 14,
  cells: [
    cell('public', 'public', 4),
    cell('public', 'internal', 3, 'Anyone', ['public', 'partners', 'contractors']),
    cell('partners', 'public', 2),
    cell('partners', 'internal', 1, 'Assigned', ['partners']),
    cell('internal', 'public', 5),
  ],
  commit_oid: 'b81e09c4ad1f',
  gaps: [
    { path: '.', reason: 'inventory incomplete' },
    { path: 'scripts/load.py', reason: 'non-literal dynamic import' },
  ],
  languages: ['rust', 'tsx', 'typescript', 'python'],
  total_confirmed_edges: 15,
  total_crossings: 4,
  unsupported_file_count: 3,
  views: [
    { anyone: false, broken_edge_count: 0, file_count: 14, id: 'internal', name: 'Internal', safe_flows: [{ edge_count: 7, target_label: 'public' }] },
    { anyone: false, broken_edge_count: 4, file_count: 10, id: 'partners', name: 'Partners', safe_flows: [{ edge_count: 2, target_label: 'public' }] },
    { anyone: false, broken_edge_count: 3, file_count: 8, id: 'contractors', name: 'Contractors', safe_flows: [] },
    { anyone: true, broken_edge_count: 3, file_count: 6, id: 'public', name: 'Public', safe_flows: [] },
  ],
}

const views = repoViews({
  views: [
    { id: 'public', name: 'Public', readers: 'anyone', zones: ['public'] },
    { id: 'partners', name: 'Partners', readers: 'assigned', zones: ['public', 'partners'] },
    { id: 'contractors', name: 'Contractors', readers: 'assigned', zones: ['public'] },
    { id: 'internal', name: 'Internal', readers: 'assigned', zones: 'all' },
  ],
  zones: ['public', 'partners', 'internal'],
})

function present(
  response: Partial<RepositoryViewClosureMatrixResponse> | null,
  { refreshError = null, refreshing = false }: { refreshError?: string | null; refreshing?: boolean } = {},
) {
  return closurePresentation({
    refreshError,
    refreshing,
    response: response && { error: null, matrix: detail, status: 'Ready', ...response },
    views,
  })
}

function summaryOf(presentation: ReturnType<typeof present>) {
  assert.equal(presentation.kind, 'ready')
  return presentation.summary
}

test('orders views broken-first including inherited crossings and computes directional flows', () => {
  const summary = summaryOf(present({}))
  assert.deepEqual(
    summary.views.map((view) => [view.viewId, view.brokenCount, view.brokenTone, view.fileCount]),
    [
      ['public', 3, 'anyone', 6],
      ['partners', 4, 'assigned', 10],
      ['contractors', 3, 'assigned', 8],
      ['internal', 0, null, 14],
    ],
  )
  assert.equal(summary.healthyViewCount, 1)
  assert.equal(summary.anyoneCrossingCount, 3)
  assert.equal(summary.unsupportedFileCount, 3)
  assert.equal(summary.meta, 'Checked main at b81e09c')
  assert.deepEqual(summary.languages, ['Python', 'Rust', 'TypeScript'])

  const pub = summary.views[0]
  assert.ok(pub)
  assert.equal(pub.selfEdgeCount, 4)
  assert.deepEqual(pub.dependsOn, [
    { broken: true, edgeCount: 3, id: 'internal', name: 'Internal', tone: 'anyone' },
  ])
  assert.deepEqual(pub.usedBy, [
    { broken: false, edgeCount: 7, id: 'internal', name: 'Internal', tone: 'safe' },
    { broken: false, edgeCount: 2, id: 'partners', name: 'Partners', tone: 'safe' },
  ])
  assert.equal(pub.brokenGroups[0]?.hiddenSampleCount, 2)

  const partners = summary.views[1]
  assert.ok(partners)
  assert.deepEqual(
    partners.brokenGroups.map((group) => [group.sourceZoneId, group.targetZoneId, group.inherited, group.edgeCount]),
    [
      ['partners', 'internal', false, 1],
      ['public', 'internal', true, 3],
    ],
  )
  assert.deepEqual(partners.dependsOn, [
    { broken: true, edgeCount: 4, id: 'internal', name: 'Internal', tone: 'assigned' },
    { broken: false, edgeCount: 2, id: 'public', name: 'Public', tone: 'safe' },
  ])

  const contractors = summary.views[2]
  assert.ok(contractors)
  assert.deepEqual(
    contractors.brokenGroups.map((group) => [group.sourceZoneId, group.targetZoneId, group.inherited, group.edgeCount]),
    [['public', 'internal', true, 3]],
  )
  assert.deepEqual(contractors.dependsOn, [
    { broken: true, edgeCount: 3, id: 'internal', name: 'Internal', tone: 'assigned' },
  ])
  assert.deepEqual(summary.brokenTargetPaths, ['internal/secret.ts'])
  assert.deepEqual(summary.candidatePaths, ['internal/secret.ts', 'partners/app.ts', 'public/app.ts'])
})

test('filters views by query or broken state and filters coverage gaps', () => {
  const summary = summaryOf(present({}))
  assert.deepEqual(
    filterViewBoundaries(summary.views, '', 'broken').map((view) => view.viewId),
    ['public', 'partners', 'contractors'],
  )
  assert.deepEqual(
    filterViewBoundaries(summary.views, 'partners/app.ts', 'all').map((view) => view.viewId),
    ['partners'],
  )
  assert.deepEqual(
    filterCoverageGaps(summary.gaps, 'dynamic').map((gap) => gap.path),
    ['scripts/load.py'],
  )
})

test('a repo with analyzed files, unsupported files, or gaps stays visible even with zero confirmed edges', () => {
  const summary = summaryOf(present({
    matrix: { ...detail, analyzed_file_count: 0, cells: [], gaps: [], total_confirmed_edges: 0, total_crossings: 0, unsupported_file_count: 5 },
  }))
  assert.equal(summary.edgeCount, 0)
  assert.equal(summary.unsupportedFileCount, 5)
})

test('responses without a usable map present their lifecycle state', () => {
  assert.deepEqual(present(null), { kind: 'loading' })
  assert.deepEqual(present({ matrix: null, status: 'Pending' }), { kind: 'pending' })
  assert.deepEqual(present({ status: 'Unsupported' }), { kind: 'unsupported' })
  assert.deepEqual(
    present({
      matrix: {
        ...detail,
        analyzed_file_count: 0,
        cells: [],
        gaps: [],
        total_confirmed_edges: 0,
        total_crossings: 0,
        unsupported_file_count: 0,
      },
    }),
    { kind: 'empty' },
  )
  assert.deepEqual(
    present({ error: 'graph build failed', matrix: null, status: 'Failed' }),
    { kind: 'failed', label: 'graph build failed' },
  )
  assert.deepEqual(
    present(null, { refreshError: 'Network down' }),
    { kind: 'failed', label: 'View dependency map unavailable' },
  )
})

test('a stale map stays visible while it refreshes or after a refresh fails', () => {
  assert.equal(summaryOf(present({ status: 'Updating' })).meta, 'Updating; showing main at b81e09c')
  assert.equal(summaryOf(present({}, { refreshing: true })).meta, 'Updating; showing main at b81e09c')
  assert.equal(summaryOf(present({}, { refreshError: 'Network down' })).meta, 'Update failed; showing main at b81e09c')
})

test('renders domain-computed inherited safe flows in both directions for views that include both sides of an import', () => {
  const summary = summaryOf(present({
    matrix: {
      ...detail,
      cells: [cell('public', 'partners', 2, 'Anyone', ['public'])],
      total_confirmed_edges: 2,
      total_crossings: 2,
      views: [
        { anyone: true, broken_edge_count: 2, file_count: 2, id: 'public', name: 'Public', safe_flows: [] },
        { anyone: false, broken_edge_count: 0, file_count: 1, id: 'partners', name: 'Partners', safe_flows: [] },
        { anyone: false, broken_edge_count: 0, file_count: 3, id: 'contractors', name: 'Contractors', safe_flows: [{ edge_count: 2, target_label: 'partners' }] },
      ],
    },
  }))
  const contractors = summary.views.find((view) => view.viewId === 'contractors')
  assert.ok(contractors)
  assert.equal(contractors.brokenCount, 0)
  assert.deepEqual(contractors.dependsOn, [
    { broken: false, edgeCount: 2, id: 'partners', name: 'Partners', tone: 'safe' },
  ])
  const partners = summary.views.find((view) => view.viewId === 'partners')
  assert.ok(partners)
  assert.deepEqual(partners.usedBy, [
    { broken: true, edgeCount: 2, id: 'public', name: 'Public', tone: 'anyone' },
    { broken: false, edgeCount: 2, id: 'contractors', name: 'Contractors', tone: 'safe' },
  ])
})

test('aggregates incoming and self flows from configured zone membership when view ids differ from zone ids, and a view with no zone of its own is not used by the views it contains', () => {
  const decoupledViews = repoViews({
    views: [
      { id: 'frontend-agent', name: 'Frontend agent', readers: 'assigned', zones: ['shared'] },
      { id: 'backend-agent', name: 'Backend agent', readers: 'assigned', zones: ['backend'] },
      { id: 'platform', name: 'Platform', readers: 'assigned', zones: ['shared', 'backend'] },
      { id: 'maintainers', name: 'Maintainers', readers: 'assigned', zones: 'all' },
    ],
    zones: ['shared', 'backend', 'secret'],
  })
  const presentation = closurePresentation({
    refreshError: null,
    refreshing: false,
    response: {
      error: null,
      matrix: {
        ...detail,
        cells: [
          cell('shared', 'shared', 4),
          cell('backend', 'shared', 2, 'Assigned', ['backend-agent']),
          cell('shared', 'secret', 1, 'Assigned', ['frontend-agent']),
        ],
        total_confirmed_edges: 7,
        total_crossings: 3,
        views: [
          { anyone: false, broken_edge_count: 1, file_count: 5, id: 'frontend-agent', name: 'Frontend agent', safe_flows: [] },
          { anyone: false, broken_edge_count: 2, file_count: 3, id: 'backend-agent', name: 'Backend agent', safe_flows: [] },
          { anyone: false, broken_edge_count: 0, file_count: 8, id: 'platform', name: 'Platform', safe_flows: [{ edge_count: 2, target_label: 'shared' }] },
          { anyone: false, broken_edge_count: 0, file_count: 10, id: 'maintainers', name: 'Maintainers', safe_flows: [] },
        ],
      },
      status: 'Ready',
    },
    views: decoupledViews,
  })
  assert.equal(presentation.kind, 'ready')
  const frontend = presentation.summary.views.find((view) => view.viewId === 'frontend-agent')
  assert.ok(frontend)
  assert.equal(frontend.selfEdgeCount, 4)
  assert.deepEqual(frontend.usedBy, [
    { broken: true, edgeCount: 2, id: 'backend-agent', name: 'Backend agent', tone: 'assigned' },
    { broken: false, edgeCount: 2, id: 'platform', name: 'Platform', tone: 'safe' },
  ])
  const platform = presentation.summary.views.find((view) => view.viewId === 'platform')
  assert.ok(platform)
  assert.deepEqual(platform.dependsOn, [
    { broken: false, edgeCount: 2, id: 'shared', name: 'shared', tone: 'safe' },
  ])
  assert.deepEqual(platform.usedBy, [])
  assert.deepEqual(
    frontend.brokenGroups.map((group) => [group.sourceZoneId, group.targetZoneId, group.inherited, group.edgeCount]),
    [['shared', 'secret', false, 1]],
  )
})
