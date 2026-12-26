import assert from 'node:assert/strict'
import test from 'node:test'
import type { RepoSummaryResponse } from '../../api/types.generated'
import { repoResourceScope } from './repo-resource-scope'

test('open pages reset when rights change, not when an answer gains a field', () => {
  const access = {
    actor: 'Member',
    view: 'private',
    can_push: true,
    can_change_file_visibility: false,
    can_manage_members: false,
    can_delete_repo: false,
  }
  const scope = (changes: object) =>
    repoResourceScope({ id: 'owner/repo', access: { ...access, ...changes } } as RepoSummaryResponse, 'viewer')
  assert.equal(scope({ added_later: 1 }), scope({}))
  for (const change of [
    { actor: 'Owner' },
    { view: 'public' },
    { can_push: false },
    { can_change_file_visibility: true },
    { can_manage_members: true },
    { can_delete_repo: true },
  ]) {
    assert.notEqual(scope(change), scope({}))
  }
})
