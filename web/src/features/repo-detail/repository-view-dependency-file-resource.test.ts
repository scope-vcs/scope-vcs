import assert from 'node:assert/strict'
import test from 'node:test'
import type { RepoSummaryResponse } from '../../api/types.generated'
import { invalidateRepoResources } from './repo-resource'
import { repoResourceScope } from './repo-resource-scope'
import {
  repositoryViewDependencyFileIdentity,
  repositoryViewDependencyFileResource,
} from './repository-dependency-map-resources'
import {
  viewFileDependencyPresentation,
  type ViewFileDependencyResult,
} from './repository-file-dependencies-model'

const repo: RepoSummaryResponse = {
  access: {
    actor: 'Public',
    can_change_file_visibility: false,
    can_delete_repo: false,
    can_manage_members: false,
    can_push: false,
    view: 'public',
  },
  change_version: 4,
  content_version: 4,
  description: null,
  git_remote_url: 'https://example.com/acme/repo.git',
  id: 'repo-1',
  lifecycle_state: 'Ready',
  vcs_backend: 'git',
  name: 'repo',
  open_request_count: 0,
  owner_handle: 'acme',
  views: [],
  website_url: null,
  zones: [],
}

const withHiddenNeighbor: ViewFileDependencyResult = {
  kind: 'map',
  status: 'Ready',
  response: {
    error: null,
    file: {
      blast_radius: { entries: [], max_depth: 3, total_visited: 0, truncated: false },
      coverage: 'Analyzed',
      direct_dependencies: [{
        coverage: 'Analyzed',
        edge_kind: 'Import',
        key: 'src/secret.ts',
        language: null,
        node_kind: 'File',
        precision: 'Confirmed',
      }],
      direct_dependents: [],
      gaps: [],
      language: 'TypeScript',
      path: 'src/app.ts',
    },
    status: 'Ready',
    view: 'public',
  },
}

function shown(identity: string) {
  const snapshot = repositoryViewDependencyFileResource.getSnapshot(identity)
  const presentation = viewFileDependencyPresentation({
    refreshError: snapshot.error === null ? null : 'Dependencies unavailable.',
    refreshing: snapshot.stale || snapshot.pending,
    result: snapshot.value,
  })
  return presentation.kind === 'map' ? presentation.map.imports.map((neighbor) => neighbor.key) : []
}

test('a repository change forgets a projected file map instead of showing its old neighbors while refreshing', () => {
  const identity = repositoryViewDependencyFileIdentity(repo, null, 'public', 'src/app.ts')
  for (const topic of ['content', 'dependencies'] as const) {
    repositoryViewDependencyFileResource.write(identity, withHiddenNeighbor, '4')
    assert.deepEqual(shown(identity), ['src/secret.ts'])
    invalidateRepoResources(repoResourceScope(repo, null), [{ topic }])
    assert.equal(repositoryViewDependencyFileResource.peek(identity), null, topic)
    assert.deepEqual(shown(identity), [], topic)
  }
  repositoryViewDependencyFileResource.clear()
})

test('new content keys a projected file map apart from the map cached for older content', () => {
  const older = repositoryViewDependencyFileIdentity(repo, null, 'public', 'src/app.ts')
  const newer = repositoryViewDependencyFileIdentity({ ...repo, content_version: 5 }, null, 'public', 'src/app.ts')
  repositoryViewDependencyFileResource.write(older, withHiddenNeighbor, '4')
  assert.notEqual(newer, older)
  assert.deepEqual(shown(newer), [])
  repositoryViewDependencyFileResource.clear()
})

test('a failed refresh drops a projected file map rather than showing it as an earlier map', async () => {
  const identity = repositoryViewDependencyFileIdentity(repo, null, 'public', 'src/app.ts')
  repositoryViewDependencyFileResource.write(identity, withHiddenNeighbor, '4')
  repositoryViewDependencyFileResource.invalidate(identity)
  await repositoryViewDependencyFileResource.ensure(identity, '4', async () => {
    throw new Error('network down')
  })
  assert.equal(repositoryViewDependencyFileResource.peek(identity), null)
  assert.deepEqual(shown(identity), [])
  repositoryViewDependencyFileResource.clear()
})
