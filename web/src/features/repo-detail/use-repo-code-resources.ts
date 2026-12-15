import type { RepoContent } from '@/api/types'
import type {
  RepoSummaryResponse,
  ViewId,
} from '@/api/types.generated'
import { displayRouteFilePath } from '@/lib/route-file'
import { useCachedResource } from '@/lib/use-cached-resource'
import { loadRepoContent, loadRepoFile } from '@/routes/-repo-code-actions'
import { useCallback, useMemo } from 'react'
import { repoContentCacheKey, repoContentResource } from './repo-content-cache'
import { loadPreparedRepoFile, repositoryLandingPath } from './repo-code-route-data'
import { repoFileCacheKey, repoFileResource } from './repo-file-cache'
import type { RepoFile } from './repo-file-highlight'
import {
  repositoryVersionSearch,
  type RepositoryVersion,
} from './repository-version'
import { useViewingAs } from './use-viewing-as'
import { useRepoScope } from './repo-layout-context'

type RepoCodeParams = { owner: string; repo: string }

export function repoCodeCacheKeys(
  repo: RepoSummaryResponse,
  accessScope: string | null,
  view: ViewId,
  path: string | null,
  version: RepositoryVersion,
) {
  if (!accessScope) return { contentIdentity: null, fileIdentity: null }
  const scope = {
    scope: accessScope,
    view,
    contentVersion: repo.content_version,
    repoId: repo.id,
    version,
  }
  return {
    contentIdentity: repoContentCacheKey(scope),
    fileIdentity: path ? repoFileCacheKey({ ...scope, path }) : null,
  }
}

export function repoCodeRefreshVersion(repo: RepoSummaryResponse, version: RepositoryVersion) {
  return version.kind === 'request' ? String(repo.change_version) : ''
}

export function useRepoCodeResources({
  file,
  params,
  repo,
  version,
}: {
  file: string | null
  params: RepoCodeParams
  repo: RepoSummaryResponse
  version: RepositoryVersion
}) {
  const { view } = useViewingAs()
  const scope = useRepoScope(repo)
  const { owner, repo: repoName } = params
  const refreshVersion = repoCodeRefreshVersion(repo, version)
  const { contentIdentity } = repoCodeCacheKeys(repo, scope, view, null, version)
  const loadContent = useCallback((signal: AbortSignal): Promise<RepoContent> => loadRepoContent({
    data: { owner, repo: repoName, view, ...repositoryVersionSearch(version) }, signal,
  }), [owner, repoName, version, view])
  const content = useCachedResource({
    fallbackError: 'Repository files are unavailable.',
    identity: contentIdentity,
    load: loadContent,
    resource: repoContentResource,
    version: refreshVersion,
  })
  const files = content.value?.files
  const filePathSet = useMemo(
    () => (files ? new Set(files.map((candidate) => displayRouteFilePath(candidate.path))) : null),
    [files],
  )
  const selectedPath = useMemo(() => {
    if (!files || !filePathSet) return file
    if (file && filePathSet.has(file)) return file
    return repositoryLandingPath(files)
  }, [file, filePathSet, files])
  const { fileIdentity } = repoCodeCacheKeys(repo, scope, view, selectedPath, version)
  const loadSelectedFile = useCallback((signal: AbortSignal) => {
    if (!selectedPath || !fileIdentity) throw new Error('No file selected.')
    return loadAddressedFile(
      { owner, repo: repoName },
      selectedPath,
      version,
      view,
      fileIdentity,
      refreshVersion,
      signal,
    )
  }, [fileIdentity, owner, refreshVersion, repoName, selectedPath, version, view])
  const selectedFile = useCachedResource({
    fallbackError: 'File content is unavailable.',
    identity: fileIdentity,
    load: loadSelectedFile,
    resource: repoFileResource,
    version: refreshVersion,
  })
  const prepareFile = useCallback((path: string) => {
    const displayPath = displayRouteFilePath(path)
    const { fileIdentity: nextIdentity } = repoCodeCacheKeys(repo, scope, view, displayPath, version)
    if (!nextIdentity) return
    void repoFileResource.ensure(nextIdentity, refreshVersion, (signal) =>
      loadAddressedFile(
        { owner, repo: repoName },
        displayPath,
        version,
        view,
        nextIdentity,
        refreshVersion,
        signal,
      ),
    )
  }, [owner, refreshVersion, repo, repoName, scope, version, view])
  return { content, file: selectedFile, prepareFile, selectedPath }
}

function loadAddressedFile(
  params: RepoCodeParams,
  path: string,
  version: RepositoryVersion,
  view: ViewId,
  identity: string,
  refreshVersion: string,
  signal: AbortSignal,
): Promise<RepoFile> {
  const data = { ...params, ...repositoryVersionSearch(version), path, view }
  return loadPreparedRepoFile({
    identity,
    load: () => loadRepoFile({ data, signal }),
    signal,
    version: refreshVersion,
  })
}
