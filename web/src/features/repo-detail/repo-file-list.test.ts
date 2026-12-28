import assert from 'node:assert/strict'
import test from 'node:test'
import type { RepoFileResponse } from '../../api/types.generated'
import { packRepoFiles, repoFileSummary, unpackRepoFiles } from './repo-file-list'

test('a packed file list keeps every path, label and position without the per-file object ID', () => {
  const oid = 'a'.repeat(64)
  const files: RepoFileResponse[] = [
    ['/README.md', 'public'], ['/a "quoted"\nname\u2028.ts', 'private'], ['/__proto__', 'agents'], ['/src/überGröße.ts', 'public'],
  ].map(([path = '', label = '']) => ({ path, label, oid, tracked: true }))
  const packed = packRepoFiles(files)
  assert.deepEqual(unpackRepoFiles(packed), files.map(({ path, label }) => ({ path, label })))
  assert.equal(packed.includes(oid), false)
})

test('a README opens in any letter case, and the usual spelling wins when a repository has two', () => {
  const landing = (...paths: string[]) => repoFileSummary(paths.map((path) => ({ path }))).landing_path
  assert.equal(landing('/docs/README.md', '/readme.md'), 'readme.md')
  assert.equal(landing('/Readme.MD', '/src/main.ts'), 'Readme.MD')
  assert.equal(landing('/README.md', '/readme.html'), 'README.md')
  assert.equal(landing('/readme.md', '/README.md'), 'README.md')
  assert.equal(landing('/docs/readme.md', '/readme.md.txt', '/README.rst'), null)
})
