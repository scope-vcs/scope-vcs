import assert from 'node:assert/strict'
import test from 'node:test'
import type {
  HistoryEntrySummaryResponse,
  RepoFileResponse,
  RequestBacklogItemResponse,
  RequestQueueItemResponse,
} from '../../api/types.generated'
import { repositorySearchFeed, repositorySearchRows, type RepositorySearchFilter, type RepositorySearchResults } from './repository-search-model'

const files = (...paths: string[]): RepoFileResponse[] =>
  paths.map((path) => ({ path, oid: '', tracked: true, label: 'public' }))

function request(handle: string, title: string, updated_at_unix = 1) {
  return { request: { id: handle, handle, title, updated_at_unix } } as RequestQueueItemResponse
}

const results: RepositorySearchResults = {
  requests: [request('storage', 'Reduce latency'), request('speed-up-file-reads', 'Fetch less data', 2)],
  asks: [
    { id: 'speed-up-file-reads', handle: 'speed-up-file-reads', title: 'Fetch less data' },
    { id: 'cache', handle: 'cache', title: 'Speed up file reads' },
  ] as RequestBacklogItemResponse[],
  history: [
    { source_id: 'push', kind: 'push' },
    { source_id: 'visible', kind: 'visibility_change' },
  ] as HistoryEntrySummaryResponse[],
}

test('an exact file beyond the old cutoff wins over earlier partial and text matches', () => {
  const paths = Array.from({ length: 101 }, (_, i) => `/src/${i}/storage-cache.ts`)
  const { rows, total } = repositorySearchRows({
    files: files(...paths, '/src/storage.ts', '/src/storage', '/storage'),
    query: 'storage',
    filter: 'all',
    results,
    limit: 4,
  })
  assert.deepEqual(rows.map((row) => row.id), ['file:/storage', 'file:/src/storage', 'file:/src/storage.ts', 'request:storage'])
  assert.equal(total, 109)
})

test('space-separated handles and exact titles lead token matches, history and body hits without duplicate asks', () => {
  const { rows, total } = repositorySearchRows({
    files: files('/src/file_read_speed.rs', '/src/read.rs'),
    filter: 'all',
    query: ' Speed up file reads ',
    results,
    limit: 10,
  })
  assert.deepEqual(rows.map((row) => row.id), [
    'request:speed-up-file-reads', 'ask:cache', 'file:/src/file_read_speed.rs',
    'history:push', 'history:visible', 'request:storage',
  ])
  assert.equal(total, rows.length)
})

test('relative navigation restricts files to the root or the literal prefix', () => {
  const empty = { asks: [], history: [], requests: [] }
  const paths = files('/README', '/src/README', '/src/readme.md', '/lib/src/README')
  function matches(query: string) {
    return repositorySearchRows({ files: paths, query, filter: 'all', results: empty, limit: 10 })
      .rows.flatMap((row) => row.kind === 'file' ? [row.path] : [])
  }
  assert.deepEqual(matches('./'), ['README'])
  assert.deepEqual(matches('./src/R'), ['src/README'])
})

test('recent results cross queue sections by date, while scoped entry points stay within their feed', () => {
  const options = { files: files('/main.ts'), query: '', results, limit: 10 }
  const ids = (filter: RepositorySearchFilter) =>
    repositorySearchRows({ ...options, filter }).rows.map((row) => row.id)
  assert.deepEqual(ids('all'), ['main', 'request:speed-up-file-reads', 'request:storage', 'history:push', 'history:visible'])
  assert.deepEqual(ids('updates'), ['history:push'])
  assert.deepEqual(ids('visibility'), ['history:visible'])
  assert.deepEqual(ids('requests'), ['request:speed-up-file-reads', 'request:storage'])
})

test('the version picker includes older revisions and only offers code destinations', () => {
  const changes = ['one', 'two', 'three', 'four'].map((id) => {
    const item = request(id, id)
    return { ...item, request: { ...item.request, change: { head_oid: id } } } as RequestQueueItemResponse
  })
  const options = {
    files: files('/main.ts'),
    filter: 'versions' as const,
    query: '',
    results: { ...results, requests: [...changes, ...results.requests] },
  }
  assert.equal(repositorySearchFeed(options.filter), 'updates')
  assert.equal(repositorySearchRows({ ...options, limit: 3 }).total, 6)
  assert.deepEqual(repositorySearchRows({ ...options, limit: 10 }).rows.map((row) => row.id), [
    'main', 'request:one', 'request:two', 'request:three', 'request:four', 'history:push',
  ])
})
