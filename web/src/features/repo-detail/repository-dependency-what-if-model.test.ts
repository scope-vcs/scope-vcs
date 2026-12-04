import assert from 'node:assert/strict'
import test from 'node:test'
import type {
  RepositoryDependencyFindingResponse,
  RepositoryViewClosureMatrixDetailResponse,
  RepositoryVisibilityWhatIfResponse,
} from '../../api/types.generated'
import { repoViews } from '../../api/repo-views'
import { closurePresentation } from './repository-dependency-closure-model'
import {
  previewBoundarySummary,
  whatIfCandidatePaths,
  whatIfDraftMove,
  whatIfPresentation,
  whatIfTargetZones,
} from './repository-dependency-what-if-model'

function finding(source_path: string, target_path: string): RepositoryDependencyFindingResponse {
  return {
    exposed_views: ['public'],
    severity: 'Anyone',
    source_label: 'public',
    source_path,
    target_label: 'internal',
    target_path,
  }
}

const matrix: RepositoryViewClosureMatrixDetailResponse = {
  analyzed_file_count: 4,
  cells: [
    {
      crossing: true,
      edge_count: 2,
      exposed_views: ['public'],
      sample_edges: [finding('web/app.ts', 'core/secret.ts'), finding('web/page.ts', 'core/secret.ts')],
      severity: 'Anyone',
      source_label: 'public',
      target_label: 'internal',
    },
    {
      crossing: false,
      edge_count: 3,
      exposed_views: [],
      sample_edges: [],
      severity: null,
      source_label: 'public',
      target_label: 'public',
    },
  ],
  commit_oid: 'b81e09c4ad1f',
  gaps: [],
  languages: ['typescript'],
  total_confirmed_edges: 5,
  total_crossings: 2,
  unsupported_file_count: 0,
  views: [
    { anyone: true, broken_edge_count: 2, file_count: 3, id: 'public', name: 'Public', safe_flows: [] },
    { anyone: false, broken_edge_count: 0, file_count: 4, id: 'internal', name: 'Internal', safe_flows: [] },
  ],
}

const views = repoViews({
  views: [
    { id: 'public', name: 'Public', readers: 'anyone', zones: ['public'] },
    { id: 'internal', name: 'Internal', readers: 'assigned', zones: 'all' },
  ],
  zones: ['public', 'internal'],
})

function response(partial: Partial<RepositoryVisibilityWhatIfResponse>): RepositoryVisibilityWhatIfResponse {
  return {
    error: null,
    status: 'Ready',
    what_if: {
      after_crossing_count: 1,
      after_anyone_count: 3,
      after_matrix: matrix,
      before_anyone_count: 3,
      before_crossing_count: 4,
      commit_oid: 'b81e09c4ad1f',
      introduced_crossing_count: 1,
      introduced_crossings: [finding('web/new.ts', 'core/secret.ts')],
      resolved_crossing_count: 4,
      resolved_crossings: [finding('web/app.ts', 'core/secret.ts')],
    },
    ...partial,
  }
}

test('candidate paths list broken targets first without duplicates', () => {
  const presentation = closurePresentation({
    refreshError: null,
    refreshing: false,
    response: { error: null, matrix, status: 'Ready' },
    views,
  })
  assert.equal(presentation.kind, 'ready')
  assert.deepEqual(whatIfCandidatePaths(presentation.summary), ['core/secret.ts', 'web/app.ts', 'web/page.ts'])
})

test('a draft becomes a move only with a path and a target zone', () => {
  assert.equal(whatIfDraftMove({ path: '  ', targetZone: 'internal' }), null)
  assert.equal(whatIfDraftMove({ path: 'core/secret.ts', targetZone: null }), null)
  assert.deepEqual(
    whatIfDraftMove({ path: ' core/secret.ts ', targetZone: 'public' }),
    { path: 'core/secret.ts', target_zone: 'public' },
  )
  const zoneNames: Record<string, string> = { public: 'Public' }
  assert.deepEqual(
    whatIfTargetZones({ zoneName: (zone) => zoneNames[zone] ?? zone, zones: ['public', 'private'] }),
    [{ id: 'public', name: 'Public' }, { id: 'private', name: 'private' }],
  )
})

test('a simulation result compares crossings before and after and previews the updated boundaries', () => {
  const presentation = whatIfPresentation(response({}), views)
  assert.equal(presentation.kind, 'result')
  assert.deepEqual(presentation.crossings, { after: 1, before: 4, delta: '−3', tone: 'better' })
  assert.deepEqual(presentation.anyone, { after: 3, before: 3, delta: 'no change', tone: 'same' })
  assert.equal(presentation.summary, "3 fewer imports would reach files some readers can't see")
  assert.equal(presentation.introduced.length, 1)
  assert.equal(presentation.resolved.length, 1)
  assert.equal(presentation.resolvedCount, 4)
  assert.equal(presentation.afterSummary.kind, 'ready')
  for (const [freshness, meta] of [
    [{ refreshError: null, status: 'Updating' }, 'Updating; showing main at b81e09c'],
    [{ refreshError: 'Network down', status: 'Ready' }, 'Update failed; showing main at b81e09c'],
  ] as const) {
    const base = closurePresentation({
      refreshError: freshness.refreshError,
      refreshing: false,
      response: { error: null, matrix: { ...matrix, total_crossings: 4 }, status: freshness.status },
      views,
    })
    assert.equal(base.kind, 'ready')
    const preview = previewBoundarySummary(base.summary, presentation.afterSummary.summary)
    assert.equal(preview.meta, meta)
    assert.equal(preview.crossingCount, 2)
  }

  const worse = whatIfPresentation(response({
    what_if: { ...response({}).what_if!, after_crossing_count: 5, before_crossing_count: 4 },
  }), views)
  assert.equal(worse.kind === 'result' && worse.crossings.delta, '+1')
  assert.equal(worse.kind === 'result' && worse.summary, "1 more import would reach files some readers can't see")
})

test('simulations without a result explain why', () => {
  assert.deepEqual(
    whatIfPresentation(response({ status: 'Pending', what_if: null }), views),
    { kind: 'status', label: 'The dependency map is still being built. Try again shortly.', tone: 'muted' },
  )
  assert.deepEqual(
    whatIfPresentation(response({ error: 'unknown zone', status: 'Failed', what_if: null }), views),
    { kind: 'status', label: 'unknown zone', tone: 'error' },
  )
  assert.equal(whatIfPresentation(response({ status: 'Unsupported', what_if: null }), views).kind, 'status')
})
