import assert from 'node:assert/strict'
import test from 'node:test'
import type {
  RepositoryDependencyFindingResponse,
  RepositoryRequestDependencyDiffDetailResponse,
  RepositoryRequestDependencyDiffResponse,
} from '../../api/types.generated'
import { requestDependencyDiffPresentation } from './repository-request-dependency-diff-model'

const crossing: RepositoryDependencyFindingResponse = {
  exposed_views: ['public'],
  severity: 'Anyone',
  source_label: 'public',
  source_path: 'web/app.ts',
  target_label: 'internal',
  target_path: 'core/secret.ts',
}

const emptyDiff: RepositoryRequestDependencyDiffDetailResponse = {
  added_edge_count: 0,
  added_edges: [],
  base_commit_oid: 'a71c9f2',
  head_commit_oid: 'b81e09c',
  new_crossing_count: 0,
  new_crossings: [],
  newly_unreferenced_files: [],
  removed_edge_count: 0,
  removed_edges: [],
  resolved_crossing_count: 0,
  resolved_crossings: [],
}

function present(
  response: Partial<RepositoryRequestDependencyDiffResponse> | null,
  diff: Partial<RepositoryRequestDependencyDiffDetailResponse> = {},
  { refreshError = null, refreshing = false }: { refreshError?: string | null; refreshing?: boolean } = {},
) {
  return requestDependencyDiffPresentation({
    refreshError,
    refreshing,
    response: response && { diff: { ...emptyDiff, ...diff }, error: null, status: 'Ready', ...response },
  })
}

test('a diff with new crossings summarizes edges, crossings, and unreferenced files', () => {
  const presentation = present({}, {
    added_edge_count: 3,
    new_crossing_count: 1200,
    new_crossings: [crossing],
    newly_unreferenced_files: ['core/old.ts'],
    removed_edge_count: 1,
    resolved_crossing_count: 1,
    resolved_crossings: [{ ...crossing, source_path: 'web/page.ts' }],
  })
  assert.equal(presentation.kind, 'diff')
  assert.equal(presentation.edges, '+3 / −1 edges')
  assert.deepEqual(presentation.highlights, [
    { label: '1200 new crossings', tone: 'danger' },
    { label: '1 resolved', tone: 'success' },
    { label: '1 file with no known references', tone: 'muted' },
  ])
  assert.deepEqual(presentation.newCrossings, [crossing])
  assert.deepEqual(presentation.unreferencedFiles, ['core/old.ts'])
  assert.equal(presentation.meta, null)
  assert.doesNotMatch(JSON.stringify(presentation), /unused|dead/i)
})

test('the diff stays hidden while pending, unsupported, loading, or unchanged', () => {
  assert.deepEqual(present(null), { kind: 'hidden' })
  assert.deepEqual(present({ diff: null, status: 'Pending' }), { kind: 'hidden' })
  assert.deepEqual(present({ status: 'Unsupported' }, { added_edge_count: 1 }), { kind: 'hidden' })
  assert.deepEqual(present({}), { kind: 'hidden' })
  assert.deepEqual(present({ diff: null, status: 'Updating' }), { kind: 'hidden' })
})

test('edge-only changes and refresh states stay visible with a note', () => {
  const edgesOnly = present({}, { added_edge_count: 1 })
  assert.equal(edgesOnly.kind === 'diff' && edgesOnly.edges, '+1 / −0 edge')
  assert.deepEqual(edgesOnly.kind === 'diff' && edgesOnly.highlights, [])
  const updating = present({ status: 'Updating' }, { added_edge_count: 2 })
  assert.equal(updating.kind === 'diff' && updating.meta, 'Updating…')
  const stale = present({}, { removed_edge_count: 2 }, { refreshError: 'Network down' })
  assert.equal(stale.kind === 'diff' && stale.meta, 'Update failed; showing earlier dependency changes')
})

test('a failed diff without earlier data reports the failure', () => {
  assert.deepEqual(
    present({ diff: null, error: 'base commit missing', status: 'Failed' }),
    { kind: 'failed', label: 'base commit missing' },
  )
  assert.deepEqual(
    present({ diff: null }, {}, { refreshError: 'Network down' }),
    { kind: 'failed', label: 'Dependency changes unavailable' },
  )
})
