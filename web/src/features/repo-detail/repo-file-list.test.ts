import assert from 'node:assert/strict'
import test from 'node:test'
import type { RepoFileResponse } from '../../api/types.generated'
import { packRepoFiles, unpackRepoFiles } from './repo-file-list'

test('a packed file list keeps every path, label and position without the per-file object ID', () => {
  const oid = 'a'.repeat(64)
  const files: RepoFileResponse[] = [
    ['/README.md', 'public'], ['/a "quoted"\nname\u2028.ts', 'private'], ['/__proto__', 'agents'], ['/src/überGröße.ts', 'public'],
  ].map(([path = '', label = '']) => ({ path, label, oid, tracked: true }))
  const packed = packRepoFiles(files)
  assert.deepEqual(unpackRepoFiles(packed), files.map(({ path, label }) => ({ path, label })))
  assert.equal(packed.includes(oid), false)
})
