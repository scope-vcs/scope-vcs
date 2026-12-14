import assert from 'node:assert/strict'
import test from 'node:test'
import type { CommitFileResponse, RequestComparisonResponse } from '@/api/types.generated'
import { requestPreviewFile, requestPreviewLines } from './request-code-preview-model'

test('the inspector only picks a changed file in the active view and current request layer', () => {
  const file: CommitFileResponse = {
    path: 'internal.ts', old_path: null, kind: 'Modified', label: 'private',
    old_mode: '100644', new_mode: '100644', old_oid: 'before', new_oid: 'after',
    lines: { kind: 'text', additions: 1, deletions: 1 },
  }
  const comparison: RequestComparisonResponse = {
    mode: 'request', inspection: 'Complete', revision_id: 'revision', head_oid: 'head', base_oid: 'parent',
    files: [
      file,
      { ...file, path: 'image.png', label: 'public', lines: { kind: 'binary' } },
      { ...file, path: 'new.ts', old_path: 'old.ts', kind: 'Renamed', label: 'public' },
    ],
  }
  const select = (layer: RequestComparisonResponse) => requestPreviewFile(
    { comparison: layer, review_revision_id: 'revision' }, 'revision', 'head', 'parent', ['public'],
  )
  assert.equal(select(comparison)?.path, 'new.ts')
  assert.equal(select({ ...comparison, files: [file] }), null)
  assert.equal(select({ ...comparison, revision_id: 'earlier' }), null)
  assert.equal(select({ ...comparison, base_oid: 'old-parent' }), null)
  assert.equal(select({ ...comparison, head_oid: 'new-head' }), null)
})

test('a replacement uses new line numbers and never borrows context from the next hunk', () => {
  const patch = [
    '--- a/file', '+++ b/file', '@@ -8,4 +7,2 @@',
    ' before', '-old', '-old2', '-old3', '+new', '\\ No newline at end of file',
    '@@ -33,1 +30,1 @@', '-other', '+unrelated',
  ].join('\n')
  assert.deepEqual(requestPreviewLines(patch), [
    { number: 7, text: 'before', change: null },
    { number: 8, text: 'new', change: 'added' },
  ])
})

test('a removal keeps the old line numbers and the last change in view', () => {
  const patch = '@@ -21,5 +18,4 @@\n first\n second\n third\n fourth\n-removed\n'
  assert.deepEqual(requestPreviewLines(patch), [
    { number: 23, text: 'third', change: null },
    { number: 24, text: 'fourth', change: null },
    { number: 25, text: 'removed', change: 'removed' },
  ])
})

test('an added file previews the implementation after leading imports and retains file line numbers', () => {
  const patch = "@@ -0,0 +1,6 @@\n+import { send } from './send'\n+\n+function deliver() {\n+  return send()\n+}\n+"
  assert.deepEqual(requestPreviewLines(patch).slice(0, 2), [
    { number: 3, text: 'function deliver() {', change: 'added' },
    { number: 4, text: '  return send()', change: 'added' },
  ])
})
