import assert from 'node:assert/strict'
import test from 'node:test'
import { FILE_PAGE_SIZE, filePage } from './file-page'

const files = Array.from({ length: FILE_PAGE_SIZE * 2 + 1 }, (_, index) => ({ path: '/docs/' + index, index }))

test('file pages cover each path once including the partial last page', () => {
  const first = filePage(files, '', 0)
  const second = filePage(files, '', first.end)
  const last = filePage(files, '', second.end)
  assert.equal(first.rows.length, FILE_PAGE_SIZE)
  assert.equal(last.rows.length, 1)
  assert.deepEqual([...first.rows, ...second.rows, ...last.rows], files)
})

test('search covers the entire view and a shorter list recovers from an old page', () => {
  const last = files.at(-1)!
  const found = filePage(files, last.path.toUpperCase(), FILE_PAGE_SIZE)
  assert.deepEqual(found, { start: 0, end: 1, total: 1, rows: [last] })
  assert.deepEqual(filePage(files, '/missing', 0).rows, [])
  assert.deepEqual(filePage(files, '   ', 0), filePage(files, '', 0))
})
