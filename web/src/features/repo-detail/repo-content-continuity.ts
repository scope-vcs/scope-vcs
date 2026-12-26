import type { RepoChangeEvent, RepoSummaryResponse } from '../../api/types.generated'
import type { CachedResourceStore } from '../../lib/cached-resource'
import { repoContentResource } from './repo-content-cache'
import { repoFileResource } from './repo-file-cache'
import { repoResourceKey, repoResourceKeyParts } from './repo-resource'

type RepoVersions = Pick<RepoSummaryResponse, 'change_version' | 'content_version'>

const ORDINARY_PUSHES: ReadonlySet<string> = new Set(['push-received', 'request-merged'])

export function createRepoContentContinuity(scope: string) {
  let proven: RepoVersions | null = null
  let latest = 0

  return function followChange({ kind, version }: RepoChangeEvent, repo: RepoVersions) {
    const reason = typeof kind === 'object' && 'RepositoryChanged' in kind ? kind.RepositoryChanged.reason : ''
    if (reason === 'config-applied') {
      forgetContent(repoContentResource, scope)
      forgetContent(repoFileResource, scope)
    }
    if (repo.change_version >= latest) {
      proven = repo
      latest = repo.change_version
    }
    if (version <= latest) return
    if (proven && version === latest + 1 && ORDINARY_PUSHES.has(reason)) {
      carryContent(repoContentResource, scope, proven.content_version, version)
      carryContent(repoFileResource, scope, proven.content_version, version)
      proven = { change_version: version, content_version: version }
    } else {
      proven = null
    }
    latest = version
  }
}

function forgetContent<T extends object>(resource: CachedResourceStore<T>, scope: string) {
  resource.removeMatching((identity) => repoResourceKeyParts(scope, identity) !== null)
}

function carryContent<T extends object>(resource: CachedResourceStore<T>, scope: string, from: number, to: number) {
  for (const identity of resource.identities()) {
    const [repoId, contentVersion, ...rest] = repoResourceKeyParts(scope, identity) ?? []
    const { error, value } = resource.getSnapshot(identity)
    if (repoId === undefined || contentVersion !== String(from) || value === null || error !== null) continue
    const next = repoResourceKey(scope, repoId, to, ...rest)
    if (resource.getSnapshot(next).version !== null) continue
    resource.write(next, value)
    resource.invalidate(next)
  }
}
