import type { RepoContent } from '@/api/types'
import type {
  RepoSummaryResponse,
  ViewId,
} from '@/api/types.generated'
import { displayRouteFilePath } from '@/lib/route-file'
import { useCachedResource } from '@/lib/use-cached-resource'
import { loadRepoContent, loadRepoFile } from '@/routes/-repo-code-actions'
import { useCallback, useEffect, useMemo } from 'react'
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
  const filePaths = useMemo(
    () => (files ? new Set(files.map((candidate) => displayRouteFilePath(candidate.path))) : null),
    [files],
  )
  const selectedPath = useMemo(() => {
    if (!files || !filePaths) return file
    if (file && filePaths.has(file)) return file
    return repositoryLandingPath(files)
  }, [file, filePaths, files])
  const { fileIdentity } = repoCodeCacheKeys(repo, scope, view, selectedPath, version)
  const loadSelectedFile = useCallback((signal: AbortSignal) => {
    if (!selectedPath) throw new Error('No file selected.')
    return loadAddressedFile({ owner, repo: repoName }, selectedPath, version, view, signal)
  }, [owner, repoName, selectedPath, version, view])
  const selectedFile = useCachedResource({
    fallbackError: 'File content is unavailable.',
    identity: fileIdentity,
    load: loadSelectedFile,
    resource: repoFileResource,
    version: refreshVersion,
  })
  const startFileLoad = useCallback((path: string) => {
    const { fileIdentity: identity } = repoCodeCacheKeys(repo, scope, view, path, version)
    if (!identity) return
    void repoFileResource.ensure(identity, refreshVersion, (signal) =>
      loadAddressedFile({ owner, repo: repoName }, path, version, view, signal))
  }, [owner, refreshVersion, repo, repoName, scope, version, view])

  const value = selectedFile.value
  useEffect(() => {
    if (!fileIdentity || !value?.pendingHighlight) return
    const snapshot = repoFileResource.getSnapshot(fileIdentity)
    if (snapshot.value !== value || snapshot.pending || snapshot.stale || snapshot.error) return
    let frame = 0
    let disposed = false
    let cancelCommit: (() => void) | undefined
    const plainPaint = new Promise<void>((resolve) => {
      frame = requestAnimationFrame(() => {
        frame = requestAnimationFrame(() => resolve())
      })
    })
    void Promise.all([value.pendingHighlight.catch(() => null), plainPaint]).then(([highlightedHtml]) => {
      if (disposed) return
      const commit = () => {
        repoFileResource.writeIfUnchanged(fileIdentity, snapshot, {
          ...value, pendingHighlight: undefined, highlightedHtml,
        }, refreshVersion)
      }
      if (typeof requestIdleCallback === 'function') {
        const idle = requestIdleCallback(commit, { timeout: 150 })
        cancelCommit = () => cancelIdleCallback(idle)
      } else {
        const task = window.setTimeout(commit, 0)
        cancelCommit = () => window.clearTimeout(task)
      }
    })
    return () => {
      disposed = true
      cancelAnimationFrame(frame)
      cancelCommit?.()
    }
  }, [fileIdentity, refreshVersion, value])
  return { content, file: selectedFile, selectedPath, startFileLoad }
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
