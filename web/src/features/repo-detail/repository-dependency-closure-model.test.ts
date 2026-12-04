import assert from 'node:assert/strict'
import test from 'node:test'
import type {
  RepositoryViewClosureCellResponse,
  RepositoryViewClosureMatrixResponse,
} from '../../api/types.generated'
import { closurePresentation, selectedClosureCell } from './repository-dependency-closure-model'

type Detail = NonNullable<RepositoryViewClosureMatrixResponse['matrix']>

function cell(
  source_label: string,
  target_label: string,
  edge_count: number,
  severity: RepositoryViewClosureCellResponse['severity'] = null,
): RepositoryViewClosureCellResponse {
  const crossing = severity !== null
  return {
    crossing,
    edge_count,
    exposed_views: crossing ? [source_label] : [],
    sample_edges: crossing
      ? [{
          exposed_views: [source_label],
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
  cells: [
    cell('public', 'public', 4),
    cell('public', 'internal', 3, 'Anyone'),
    cell('partners', 'internal', 1, 'Assigned'),
    cell('internal', 'public', 0),
  ],
  commit_oid: 'b81e09c4ad1f',
  total_confirmed_edges: 8,
  total_crossings: 4,
  views: [
    { anyone: true, id: 'public', name: 'Public' },
    { anyone: false, id: 'partners', name: 'Partners' },
    { anyone: false, id: 'internal', name: 'Internal' },
  ],
}

function present(
  response: Partial<RepositoryViewClosureMatrixResponse> | null,
  { refreshError = null, refreshing = false }: { refreshError?: string | null; refreshing?: boolean } = {},
) {
  return closurePresentation({
    refreshError,
    refreshing,
    response: response && { error: null, matrix: detail, status: 'Ready', ...response },
  })
}

function matrixOf(presentation: ReturnType<typeof present>) {
  assert.equal(presentation.kind, 'matrix')
  return presentation.matrix
}

test('every view pair becomes a cell toned by its worst crossing, with empty pairs dashed', () => {
  const matrix = matrixOf(present({}))
  assert.deepEqual(
    matrix.rows.map((row) => [row.view.id, row.cells.map((value) => `${value.text}:${value.tone}`)]),
    [
      ['public', ['4:safe', '—:empty', '3:anyone']],
      ['partners', ['—:empty', '—:empty', '1:assigned']],
      ['internal', ['—:empty', '—:empty', '—:empty']],
    ],
  )
  assert.equal(matrix.summary, "4 of 8 imports reach files some readers can't see")
  assert.equal(matrix.meta, 'Checked main at b81e09c')
})

test('a crossing cell keeps its samples and counts the imports its samples leave out', () => {
  const matrix = matrixOf(present({}))
  const keyAt = (row: number, column: number) => matrix.rows.at(row)?.cells.at(column)?.key ?? null
  const anyone = selectedClosureCell(matrix, keyAt(0, 2))
  assert.ok(anyone)
  assert.equal(anyone.samples.length, 1)
  assert.equal(anyone.hiddenSampleCount, 2)
  assert.deepEqual(anyone.exposedViews, ['public'])
  assert.equal(selectedClosureCell(matrix, keyAt(0, 0)), null)
  assert.equal(selectedClosureCell(matrix, keyAt(2, 0)), null)
})

test('a map with no crossings says every import stays visible', () => {
  const matrix = matrixOf(present({
    matrix: { ...detail, cells: [cell('public', 'public', 1)], total_confirmed_edges: 1, total_crossings: 0 },
  }))
  assert.equal(matrix.summary, "1 import checked; every imported file is visible to its importer's readers")
})

test('responses without a usable map present their lifecycle state', () => {
  assert.deepEqual(present(null), { kind: 'loading' })
  assert.deepEqual(present({ matrix: null, status: 'Pending' }), { kind: 'pending' })
  assert.deepEqual(present({ status: 'Unsupported' }), { kind: 'unsupported' })
  assert.deepEqual(present({ matrix: { ...detail, cells: [], total_confirmed_edges: 0, total_crossings: 0 } }), { kind: 'empty' })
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
  assert.equal(matrixOf(present({ status: 'Updating' })).meta, 'Updating; showing main at b81e09c')
  assert.equal(matrixOf(present({}, { refreshing: true })).meta, 'Updating; showing main at b81e09c')
  assert.equal(matrixOf(present({}, { refreshError: 'Network down' })).meta, 'Update failed; showing main at b81e09c')
})
