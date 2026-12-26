import assert from 'node:assert/strict'
import test from 'node:test'
import type { RepoChangeEvent } from '../../api/types.generated'
import { repoContentCacheKey, repoContentResource } from './repo-content-cache'
import { createRepoContentContinuity } from './repo-content-continuity'
import { repoFileCacheKey, repoFileResource } from './repo-file-cache'
import { invalidateRepoResources, topicsOf } from './repo-resource'
import '../../lib/page-state-test-fixtures'

const list = { clone_remote_url: 'remote', files: [{ path: '/notes/plan.md', oid: 'one', label: 'private', tracked: true }] }
const file = { content: { kind: 'text' as const, text: 'plan' }, highlightedHtml: null, oid: 'one', path: '/notes/plan.md', size_bytes: 4, label: 'private' }
const place = (contentVersion: number) => ({ scope: 'maya', repoId: 'repo', view: 'private', version: { kind: 'main' as const }, contentVersion })
const listAt = (version: number) => repoContentCacheKey(place(version))
const fileAt = (version: number) => repoFileCacheKey({ ...place(version), path: 'notes/plan.md' })
const summary = (change_version: number, content_version: number) => ({ change_version, content_version })

function open() {
  repoContentResource.clear()
  repoFileResource.clear()
  repoContentResource.write(listAt(4), list)
  repoFileResource.write(fileAt(4), file)
  const follow = createRepoContentContinuity('maya')
  return (reason: string, version: number, repo = summary(6, 4)) => {
    const event: RepoChangeEvent = { repo_id: 'repo', incarnation_id: 'incarnation', kind: { RepositoryChanged: { reason } }, version }
    follow(event, repo)
    invalidateRepoResources('maya', topicsOf(event, { versioned: true }))
  }
}

test('ordinary pushes keep the list and file on screen until one refresh replaces them', async () => {
  const changed = open()
  changed('request-revised', 0)
  changed('push-received', 7)
  changed('request-merged', 8)
  assert.equal(repoContentResource.getSnapshot(listAt(4)).stale, false, 'the list of the version still on screen is not read again')
  assert.equal(repoContentResource.peek(listAt(8)), list)
  assert.equal(repoFileResource.peek(fileAt(8)), file)
  const next = { ...list, files: [] }
  assert.equal(await repoContentResource.ensure(listAt(8), '', async () => next), next)
  repoContentResource.invalidate(listAt(8))
  await repoContentResource.ensure(listAt(8), '', async () => { throw new Error('refused') })
  assert.equal(repoContentResource.peek(listAt(8)), null, 'names a refused refresh cannot confirm are dropped')
})

test('a rule change drops the list and file at once', () => {
  const changed = open()
  changed('push-received', 7)
  changed('config-applied', 7)
  for (const version of [4, 7]) {
    assert.equal(repoContentResource.peek(listAt(version)), null)
    assert.equal(repoFileResource.peek(fileAt(version)), null)
  }
})

for (const [name, events] of [
  ['a missed change before it', [['push-received', 8]]],
  ['a change of members before it', [['member-permissions-changed', 7], ['push-received', 8]]],
  ['a rule change it carries', [['config-applied', 7], ['push-received', 8]]],
  ['a reason this build does not know', [['rules-rewritten', 7], ['push-received', 8]]],
  ['a reason the viewer may not see', [['repo-changed', 0]]],
] as const) {
  test(`a push is not trusted to keep the list after ${name}`, () => {
    const changed = open()
    for (const [reason, version] of events) changed(reason, version)
    assert.equal(repoContentResource.peek(listAt(8)), null)
    assert.equal(repoFileResource.peek(fileAt(8)), null)
    repoContentResource.write(listAt(8), list)
    changed('push-received', 9, summary(8, 8))
    assert.equal(repoContentResource.peek(listAt(9)), list, 'a refreshed summary restores the proof')
  })
}
