import type { ViewId } from '@/api/types.generated'
import type { RepoContent } from '@/api/types'
import { createRepoResource, repoResourceKey } from './repo-resource'
import { repositoryVersionKey, type RepositoryVersion } from './repository-version'

export const repoContentResource = createRepoResource<RepoContent>({
  name: 'repoContent',
  invalidatedBy: ['content', 'requestHead'],
  affectedBy: (change, key) => change.topic !== 'requestHead'
    || change.requestId === undefined
    || key[3] === repositoryVersionKey({ kind: 'request', id: change.requestId }),
  maxEntries: 8,
  maxWeight: 8 * 1024 * 1024,
  weightOf: approximateContentBytes,
})

type RepoContentIdentity = {
  scope: string
  view: ViewId
  contentVersion: number
  repoId: string
  version: RepositoryVersion
}

export function repoContentCacheKey(identity: RepoContentIdentity) {
  const { scope, repoId, contentVersion, view, version } = identity
  return repoResourceKey(scope, repoId, contentVersion, view, repositoryVersionKey(version))
}

function approximateContentBytes(content: RepoContent) {
  return content.clone_remote_url.length * 2 + content.files.reduce(
    (bytes, file) => bytes + file.path.length * 2 + file.oid.length * 2 + 32,
    0,
  )
}
