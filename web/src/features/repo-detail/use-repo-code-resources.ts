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
import { loadRepoFileWhenReady, repositoryLandingPath } from './repo-code-route-data'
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
  loadFile = true,
  params,
  repo,
  version,
}: {
  file: string | null
  loadFile?: boolean
  params: RepoCodeParams
  repo: RepoSummaryResponse
  version: RepositoryVersion
}) {
  const { view } = useViewingAs()
  const scope = useRepoScope(repo)
  const { owner, repo: repoName } = params
  const refreshVersion = repoCodeRefreshVersion(repo, version)
  const { contentIdentity } = repoCodeCacheKeys(repo, scope, view, null, version)
  const loadContent = useCallback(
    (signal: AbortSignal) => loadVersionContent({ owner, repo: repoName }, version, view, signal),
    [owner, repoName, version, view],
  )
  const content = useCachedResource({
    fallbackError: 'Repository files are unavailable.',
    identity: contentIdentity,
    load: loadContent,
    resource: repoContentResource,
    version: refreshVersion,
  })
  const files = content.value?.files
  const selectedPath = useMemo(() => selectedRepoFilePath(files, file), [file, files])
  const { fileIdentity } = repoCodeCacheKeys(repo, scope, view, selectedPath, version)
  const loadSelectedFile = useCallback((signal: AbortSignal) => {
    if (!selectedPath) throw new Error('No file selected.')
    return loadAddressedFile({ owner, repo: repoName }, selectedPath, version, view, signal)
  }, [owner, repoName, selectedPath, version, view])
  const selectedFile = useCachedResource({
    fallbackError: 'File content is unavailable.',
    identity: loadFile ? fileIdentity : null,
    load: loadSelectedFile,
    resource: repoFileResource,
    version: refreshVersion,
  })
  return { content, file: selectedFile, selectedPath }
}

function selectedRepoFilePath(files: RepoContent['files'] | undefined, file: string | null) {
  if (!files) return file
  if (file && files.some((candidate) => displayRouteFilePath(candidate.path) === file)) return file
  return repositoryLandingPath(files)
}

function loadVersionContent(params: RepoCodeParams, version: RepositoryVersion, view: ViewId, signal: AbortSignal): Promise<RepoContent> {
  return loadRepoContent({ data: { ...params, view, ...repositoryVersionSearch(version) }, signal })
}

export async function preloadRepoCode({
  file,
  loadFile,
  params,
  repo,
  scope,
  version,
  view,
}: {
  file: string | null
  loadFile: boolean
  params: RepoCodeParams
  repo: RepoSummaryResponse
  scope: string
  version: RepositoryVersion
  view: ViewId
}) {
  const refreshVersion = repoCodeRefreshVersion(repo, version)
  const { contentIdentity } = repoCodeCacheKeys(repo, scope, view, null, version)
  if (!contentIdentity) return
  const content = await repoContentResource.ensure(
    contentIdentity,
    refreshVersion,
    (signal) => loadVersionContent(params, version, view, signal),
  ) ?? repoContentResource.peek(contentIdentity)
  if (!loadFile) return
  const path = selectedRepoFilePath(content?.files, file)
  const { fileIdentity } = repoCodeCacheKeys(repo, scope, view, path, version)
  if (!path || !fileIdentity) return
  await repoFileResource.ensure(
    fileIdentity,
    refreshVersion,
    (signal) => loadAddressedFile(params, path, version, view, signal),
  )
}

async function loadAddressedFile(
  params: RepoCodeParams,
  path: string,
  version: RepositoryVersion,
  view: ViewId,
  signal: AbortSignal,
): Promise<RepoFile> {
  const data = { ...params, ...repositoryVersionSearch(version), path, view }
  const file = await loadRepoFileWhenReady({
    load: () => loadRepoFile({ data, signal }),
    signal,
  })
  if (!file) throw new Error('This file is no longer available in the current scoped view.')
  return file
}
