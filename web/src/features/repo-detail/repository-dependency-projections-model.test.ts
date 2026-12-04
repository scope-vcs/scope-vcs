import assert from 'node:assert/strict'
import test from 'node:test'
import type {
  RepositoryDependencyProjectionsResponse,
  RepositoryDivergentResolutionResponse,
  RepositoryViewProjectionSummaryResponse,
} from '../../api/types.generated'
import { projectionsPresentation } from './repository-dependency-projections-model'

function divergence(
  full_target: string | null,
  projected_target: string | null,
): RepositoryDivergentResolutionResponse {
  return { edge_kind: 'Import', full_target, projected_target, source_path: 'src/app.ts', view_id: 'public' }
}

function projection(
  overrides: Partial<RepositoryViewProjectionSummaryResponse> = {},
): RepositoryViewProjectionSummaryResponse {
  return {
    comparison_available: true,
    divergent_resolutions: [],
    edge_count: 12,
    error: null,
    gap_count: 1,
    node_count: 9,
    status: 'Ready',
    view_id: 'public',
    view_manifest_hash: 'manifest',
    view_name: 'Public',
    ...overrides,
  }
}

function present(
  response: Partial<RepositoryDependencyProjectionsResponse> | null,
  { refreshError = null, refreshing = false }: { refreshError?: string | null; refreshing?: boolean } = {},
) {
  return projectionsPresentation({
    refreshError,
    refreshing,
    response: response && {
      commit_oid: 'b81e09c4ad1f',
      error: null,
      projections: [projection()],
      status: 'Ready',
      ...response,
    },
  })
}

function rowsOf(presentation: ReturnType<typeof present>) {
  assert.equal(presentation.kind, 'views')
  return presentation.rows
}

test('a ready projection reports its analyzed imports and gaps', () => {
  const presentation = present({})
  assert.equal(presentation.kind, 'views')
  assert.equal(presentation.meta, 'Checked main at b81e09c')
  const [row] = presentation.rows
  assert.ok(row)
  assert.deepEqual(
    [row.viewId, row.viewName, row.status, row.counts, row.error, row.divergenceSummary],
    ['public', 'Public', { label: 'Analyzed', variant: 'success' }, '12 imports · 1 gap', null, 'Every import resolves as in the full view'],
  )
})

test('divergent resolutions describe how the view resolves each import', () => {
  const [row] = rowsOf(present({
    projections: [projection({
      divergent_resolutions: [
        divergence('src/internal/secret.ts', 'src/public/stub.ts'),
        divergence('src/internal/secret.ts', null),
        divergence(null, 'src/public/shim.ts'),
      ],
    })],
  }))
  assert.ok(row)
  assert.equal(row.divergenceSummary, '3 imports resolve differently than in the full view')
  assert.deepEqual(row.divergences.map((value) => value.summary), [
    'resolves to src/public/stub.ts instead of src/internal/secret.ts',
    'loses resolution to src/internal/secret.ts in this view',
    'resolves to src/public/shim.ts only in this view',
  ])
  assert.deepEqual(
    row.divergences[0]?.parts.filter((part) => part.kind === 'path').map((part) => part.path),
    ['src/public/stub.ts', 'src/internal/secret.ts'],
  )
  assert.equal(row.divergences[1]?.sourcePath, 'src/app.ts')
  assert.equal(new Set(row.divergences.map((value) => value.key)).size, 3)
})

test('an analyzed view without a matching full graph waits instead of claiming agreement', () => {
  const rows = rowsOf(present({
    projections: [
      projection({ comparison_available: false }),
      projection({ comparison_available: false, status: 'Updating', view_id: 'partners', view_name: 'Partners' }),
    ],
  }))
  assert.deepEqual(
    rows.map((row) => [row.viewId, row.counts, row.divergences, row.divergenceSummary]),
    [
      ['public', '12 imports · 1 gap', [], 'Waiting for matching full-view analysis to compare resolutions'],
      ['partners', '12 imports · 1 gap', [], 'Waiting for matching full-view analysis to compare resolutions'],
    ],
  )
})

test('pending and failed views show their state without counts', () => {
  const rows = rowsOf(present({
    projections: [
      projection({ edge_count: 0, gap_count: 0, status: 'Pending', view_id: 'partners', view_name: 'Partners' }),
      projection({ error: 'parse failed', status: 'Failed', view_id: 'docs', view_name: 'Docs' }),
      projection({ status: 'Failed', view_id: 'beta', view_name: 'Beta' }),
    ],
  }))
  assert.deepEqual(
    rows.map((row) => [row.viewId, row.status.label, row.counts, row.error, row.divergenceSummary]),
    [
      ['partners', 'Pending', null, null, null],
      ['docs', 'Failed', null, 'parse failed', null],
      ['beta', 'Failed', null, 'Analysis failed', null],
    ],
  )
})

test('responses without projections present their lifecycle state', () => {
  assert.deepEqual(present(null), { kind: 'loading' })
  assert.deepEqual(present({ projections: [] }), { kind: 'empty' })
  assert.deepEqual(present({ status: 'Unsupported' }), { kind: 'empty' })
  assert.deepEqual(present({ projections: [], status: 'Pending' }), { kind: 'pending' })
  assert.deepEqual(
    present({ error: 'graph build failed', projections: [], status: 'Failed' }),
    { kind: 'failed', label: 'graph build failed' },
  )
  assert.deepEqual(
    present(null, { refreshError: 'Network down' }),
    { kind: 'failed', label: 'View import resolution unavailable' },
  )
})

test('stale projections stay visible while they refresh or after a refresh fails', () => {
  assert.equal(present({ status: 'Updating' }).kind, 'views')
  const meta = (presentation: ReturnType<typeof present>) => (presentation.kind === 'views' ? presentation.meta : null)
  assert.equal(meta(present({ status: 'Updating' })), 'Updating; showing main at b81e09c')
  assert.equal(meta(present({}, { refreshing: true })), 'Updating; showing main at b81e09c')
  const failed = present({}, { refreshError: 'Network down' })
  assert.equal(meta(failed), 'Update failed; showing main at b81e09c')
  assert.equal(failed.kind === 'views' && failed.refreshFailed, true)
  const ready = present({})
  assert.equal(ready.kind === 'views' && ready.refreshFailed, false)
})
