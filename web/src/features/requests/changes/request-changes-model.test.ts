import assert from 'node:assert/strict'
import test from 'node:test'
import { leftOutFilesNote, requestChangeSelection, requestRevisionPin, requestChangesPresentation, revisionNotRecorded } from './request-changes-model'
import { diffStatOfFiles } from '../../../lib/diff-stat'
import type { RequestRevisionListResponse } from '@/api/types.generated'

const revisions: RequestRevisionListResponse['revisions'] = [
  revision('revision-1', 1, ['commit-a', 'commit-b']),
  revision('revision-2', 4, ['commit-c']),
]

test('defaults to the newest revision and its newest commit', () => {
  const selection = requestChangeSelection(revisions, 'revision-2', {})
  assert.equal(selection.revision?.id, 'revision-2')
  assert.equal(selection.commit, 'commit-c')
  assert.equal(selection.error, null)
})

test('keeps the newest revision selected when it predates native storage', () => {
  const hiddenLatest = revision('revision-3', 6, [], 'Unavailable')
  const selection = requestChangeSelection(
    [...revisions, hiddenLatest],
    'revision-3',
    {},
  )
  assert.equal(selection.revision?.id, 'revision-3')
  assert.equal(selection.commit, null)
  assert.equal(selection.error, revisionNotRecorded)
  const model = requestChangesPresentation(
    { comparison: null, has_earlier_revisions: false, review_revision_id: 'revision-3', revisions: [hiddenLatest] },
    {},
    'public',
    'repo',
  )
  assert.equal(model.selectedCommit, null)
  assert.equal(model.error, revisionNotRecorded)
})

test('an explicit revision remains pinned when a newer revision arrives', () => {
  const newer = revision('revision-3', 6, ['commit-d'])
  const selection = requestChangeSelection(
    [...revisions, newer],
    'revision-3',
    { revision: 'revision-2' },
  )
  assert.equal(selection.revision?.id, 'revision-2')
  assert.equal(selection.commit, 'commit-c')
})

test('initial selection becomes an explicit revision pin before refreshes', () => {
  const initial = requestChangeSelection(revisions, 'revision-2', {})
  assert.deepEqual(
    requestRevisionPin(initial.revision, initial.commit, undefined),
    { commit: 'commit-c', revision: 'revision-2' },
  )
  assert.equal(
    requestRevisionPin(initial.revision, initial.commit, 'revision-2'),
    null,
  )
})

for (const view of ['public', 'restricted']) {
  test(`${view} request and push comparisons show only the selected child layer at its parent pin`, () => {
    const child = revision('child-revision', 2, ['parent-commit', 'child-commit'])
    child.base = { kind: 'request', request_id: 'parent', revision_id: 'parent-revision', head_oid: 'parent-commit' }
    for (const mode of ['request', 'push'] as const) {
      const response: RequestRevisionListResponse = {
        comparison: {
          revision_id: child.id,
          mode,
          base_oid: 'parent-commit',
          head_oid: 'child-commit',
          inspection: 'Complete',
          files: child.commits[1]!.files,
        },
        has_earlier_revisions: false,
        review_revision_id: child.id,
        revisions: [child],
      }
      const model = requestChangesPresentation(response, { revision: child.id, comparison: mode }, view, 'repo')
      assert.equal(model.error, null)
      assert.equal(model.mode, mode)
      assert.equal(model.selectedCommitOid, null)
      assert.equal(model.selectedFilePath, '/child-commit.txt')
      assert.equal(model.selectedCommit?.logical_commit_id, 'child-commit')
      assert.deepEqual(model.selectedCommit.files.map(({ path }) => path), ['/child-commit.txt'])
      const unavailable = requestChangesPresentation({ ...response, comparison: null }, { comparison: mode }, view, 'repo')
      assert.equal(unavailable.selectedCommit, null)
      assert.match(unavailable.error ?? '', /could not be inspected/)
    }
  })
}

test('selected-revision file lists drive every mode while other revisions keep only their counts', () => {
  const older = revision('revision-1', 1, ['commit-old'])
  const selected = revision('revision-2', 2, ['commit-new'])
  for (const commit of older.commits) {
    commit.files = []
    commit.change_count = 40
  }
  const commit = selected.commits[0]!
  commit.change_count = 2
  const selectedFiles = [commit.files[0]!, { ...commit.files[0]!, path: 'other.txt' }]
  for (const mode of ['request', 'commit'] as const) {
    const response: RequestRevisionListResponse = {
      comparison: {
        revision_id: selected.id,
        mode,
        base_oid: 'base',
        head_oid: 'commit-new',
        files: selectedFiles,
        inspection: 'Complete',
      },
      has_earlier_revisions: false,
      review_revision_id: selected.id,
      revisions: [older, selected],
    }
    const model = requestChangesPresentation(
      response,
      { comparison: mode, commit: mode === 'commit' ? 'commit-new' : undefined },
      'public',
      'repo',
    )
    assert.equal(model.error, null, mode)
    assert.equal(model.selectedFile?.path, '/commit-new.txt', mode)
    const linked = requestChangesPresentation(response, { comparison: mode, path: '/other.txt' }, 'public', 'repo')
    assert.equal(linked.selectedFile?.path, '/other.txt', mode)
    const stale = requestChangesPresentation(response, { comparison: mode, path: '/missing.txt' }, 'public', 'repo')
    assert.equal(stale.selectedFile, null, mode)
    assert.equal(stale.selectedFilePath, '/missing.txt', mode)
    assert.deepEqual(model.commits.map(({ change_count }) => change_count), [2], mode)
  }
  const olderModel = requestChangesPresentation(
    {
      comparison: null,
      has_earlier_revisions: false,
      review_revision_id: selected.id,
      revisions: [older, selected],
    },
    { comparison: 'commit', revision: older.id },
    'public',
    'repo',
  )
  assert.deepEqual(olderModel.commits.map(({ change_count }) => change_count), [40])
})

test('a cut file list says how many files it leaves out', () => {
  const selected = revision('revision-1', 1, ['commit-new'])
  const commit = selected.commits[0]!
  commit.change_count = 12_055
  commit.files_truncated = true
  const detail = (mode: 'request' | 'push' | 'commit') => {
    const { selectedCommit } = requestChangesPresentation({
      comparison: {
        revision_id: selected.id,
        mode,
        base_oid: 'base',
        head_oid: 'commit-new',
        files: commit.files,
        inspection: 'Incomplete',
      },
      has_earlier_revisions: false,
      review_revision_id: selected.id,
      revisions: [selected],
    }, { comparison: mode }, 'public', 'repo')
    assert.ok(selectedCommit)
    assert.equal(diffStatOfFiles(selectedCommit), null, mode)
    return selectedCommit
  }
  for (const mode of ['request', 'commit'] as const) {
    assert.match(leftOutFilesNote(detail(mode)) ?? '', /1 of 12,055/, mode)
  }
  const push = leftOutFilesNote(detail('push'))
  assert.ok(push)
  assert.doesNotMatch(push, /12,055/, 'a push can change fewer files than its request')
})

function revision(
  id: string,
  position: number,
  commits: string[],
  inspection: RequestRevisionListResponse['revisions'][number]['inspection'] = 'Complete',
): RequestRevisionListResponse['revisions'][number] {
  return {
    base: { kind: 'main' as const, review_base_oid: 'base' },
    base_version: 1,
    actor: { handle: 'adam', id: 'user-1' },
    commits: commits.map((oid) => ({
      author: 'Adam <adam@example.com>',
      authored_at_unix: position,
      change_count: 1,
      files: [{
        kind: 'Modified' as const,
        new_mode: '100644',
        new_oid: oid,
        old_mode: '100644',
        old_path: null,
        old_oid: 'base',
        path: `${oid}.txt`,
        label: 'public' as const,
        lines: { kind: 'text' as const, additions: 1, deletions: 0 },
      }],
      message: `Commit ${oid}`,
      oid,
      parent_oids: ['base'],
      files_truncated: false,
    })),
    created_at_unix: position,
    id,
    inspection,
    new_head_oid: commits.at(-1) ?? 'base',
    old_head_oid: 'base',
    position,
  }
}
