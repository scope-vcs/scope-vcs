import type { RepoContent, RepoFileSummary } from '@/api/types'
import type {
  RepoSummaryResponse,
  ViewId,
} from '@/api/types.generated'
import { displayRouteFilePath } from '@/lib/route-file'
import { useCachedResource } from '@/lib/use-cached-resource'
import { loadRepoFile, loadRepoFileList, loadRepoFileSummary } from '@/routes/-repo-code-actions'
import { useCallback, useMemo } from 'react'
import { isRepositoryMarkdownPath } from '../../components/repository-markdown'
import { prepareMarkdown } from '../markdown/markdown-drawing-resource'
import { repoContentCacheKey, repoContentResource, repoFileSummaryResource } from './repo-content-cache'
import { loadRepoFileWhenReady, repositoryLandingPath } from './repo-code-route-data'
import { repoFileCacheKey, repoFileResource } from './repo-file-cache'
import type { RepoFile } from './repo-file-highlight'
import { repoFileSummary, unpackRepoFiles } from './repo-file-list'
import {
  repositoryVersionSearch,
  type RepositoryVersion,
} from './repository-version'
import { useViewingAs } from './use-viewing-as'
import { useRepoScope } from './repo-layout-context'

type RepoCodeParams = { owner: string; repo: string }

const MAIN = { kind: 'main' } as const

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
  const content = useRepoFileList({ params, repo, version })
  const files = content.value?.files
  const selectedPath = useMemo(() => selectedRepoFilePath(files, file), [file, files])
  const selectedFile = useSelectedRepoFile({ params, repo, selectedPath, version })
  return { content, file: selectedFile, selectedPath }
}

export function useRepoFileList({ enabled = true, params, repo, version }: {
  enabled?: boolean
  params: RepoCodeParams
  repo: RepoSummaryResponse
  version: RepositoryVersion
}) {
  const { view } = useViewingAs()
  const scope = useRepoScope(repo)
  const { owner, repo: repoName } = params
  const load = useCallback(
    (signal: AbortSignal) => loadVersionContent({ owner, repo: repoName }, version, view, signal),
    [owner, repoName, version, view],
  )
  return useCachedResource({
    fallbackError: 'Repository files are unavailable.',
    identity: enabled ? repoCodeCacheKeys(repo, scope, view, null, version).contentIdentity : null,
    load,
    resource: repoContentResource,
    version: repoCodeRefreshVersion(repo, version),
  })
}

export function useRepoFileSummary({ params, repo }: { params: RepoCodeParams; repo: RepoSummaryResponse }) {
  const { view } = useViewingAs()
  const scope = useRepoScope(repo)
  const { owner, repo: repoName } = params
  const { contentIdentity } = repoCodeCacheKeys(repo, scope, view, null, MAIN)
  const load = useCallback(
    (signal: AbortSignal) => loadMainFileSummary({ owner, repo: repoName }, contentIdentity, view, signal),
    [contentIdentity, owner, repoName, view],
  )
  return useCachedResource({
    fallbackError: 'Repository files are unavailable.',
    identity: contentIdentity,
    load,
    resource: repoFileSummaryResource,
  })
}

export function useSelectedRepoFile({ enabled = true, params, repo, selectedPath, version }: {
  enabled?: boolean
  params: RepoCodeParams
  repo: RepoSummaryResponse
  selectedPath: string | null
  version: RepositoryVersion
}) {
  const { view } = useViewingAs()
  const scope = useRepoScope(repo)
  const { owner, repo: repoName } = params
  const { fileIdentity } = repoCodeCacheKeys(repo, scope, view, selectedPath, version)
  const loadSelectedFile = useCallback((signal: AbortSignal) => {
    if (!selectedPath) throw new Error('No file selected.')
    return loadAddressedFile({ owner, repo: repoName }, selectedPath, version, view, signal)
  }, [owner, repoName, selectedPath, version, view])
  return useCachedResource({
    fallbackError: 'File content is unavailable.',
    identity: enabled ? fileIdentity : null,
    load: loadSelectedFile,
    resource: repoFileResource,
    version: repoCodeRefreshVersion(repo, version),
  })
}

function selectedRepoFilePath(files: RepoContent['files'] | undefined, file: string | null) {
  if (!files) return file
  if (file && files.some((candidate) => displayRouteFilePath(candidate.path) === file)) return file
  return repositoryLandingPath(files)
}

async function loadVersionContent(params: RepoCodeParams, version: RepositoryVersion, view: ViewId, signal: AbortSignal): Promise<RepoContent> {
  const { packed_files, ...content } = await loadRepoFileList({ data: { ...params, view, ...repositoryVersionSearch(version) }, signal })
  return { ...content, files: unpackRepoFiles(packed_files) }
}

function loadMainFileSummary(params: RepoCodeParams, contentIdentity: string | null, view: ViewId, signal: AbortSignal): Promise<RepoFileSummary> {
  const held = contentIdentity ? repoContentResource.getSnapshot(contentIdentity) : null
  if (held?.value && !held.stale && !held.pending && held.error === null) return Promise.resolve(repoFileSummary(held.value.files))
  return loadRepoFileSummary({ data: { ...params, view }, signal })
}

export async function preloadRepoFileSummary({ loadReadme, params, repo, scope, view }: {
  loadReadme: boolean
  params: RepoCodeParams
  repo: RepoSummaryResponse
  scope: string
  view: ViewId
}) {
  const { contentIdentity } = repoCodeCacheKeys(repo, scope, view, null, MAIN)
  if (!contentIdentity) return
  const summary = await repoFileSummaryResource.ensure(
    contentIdentity,
    '',
    (signal) => loadMainFileSummary(params, contentIdentity, view, signal),
  ) ?? repoFileSummaryResource.peek(contentIdentity)
  if (loadReadme) await preloadSelectedFile(params, repo, scope, summary?.landing_path ?? null, MAIN, view)
}

export function preloadShownRepoFileList({ params, repo, scope, view, linksToCode }: {
  linksToCode: boolean
  params: RepoCodeParams
  repo: RepoSummaryResponse
  scope: string
  view: ViewId
}) {
  const { contentIdentity } = repoCodeCacheKeys(repo, scope, view, null, MAIN)
  if (!contentIdentity || (!linksToCode && !repoFileSummaryResource.peek(contentIdentity))) return
  void preloadRepoFileList({ params, repo, scope, version: MAIN, view }).then(() => {
    if (repoContentResource.getSnapshot(contentIdentity).error !== null) repoContentResource.invalidate(contentIdentity)
  })
  return () => {
    if (repoContentResource.getSnapshot(contentIdentity).pending) repoContentResource.invalidate(contentIdentity)
  }
}

export async function preloadRepoFileList({ params, repo, scope, version, view }: {
  params: RepoCodeParams
  repo: RepoSummaryResponse
  scope: string
  version: RepositoryVersion
  view: ViewId
}) {
  const { contentIdentity } = repoCodeCacheKeys(repo, scope, view, null, version)
  if (!contentIdentity) return null
  return await repoContentResource.ensure(
    contentIdentity,
    repoCodeRefreshVersion(repo, version),
    (signal) => loadVersionContent(params, version, view, signal),
  ) ?? repoContentResource.peek(contentIdentity)
}

export async function preloadRepoCode({
  file,
  params,
  repo,
  scope,
  version,
  view,
}: {
  file: string | null
  params: RepoCodeParams
  repo: RepoSummaryResponse
  scope: string
  version: RepositoryVersion
  view: ViewId
}) {
  const content = await preloadRepoFileList({ params, repo, scope, version, view })
  await preloadSelectedFile(params, repo, scope, selectedRepoFilePath(content?.files, file), version, view)
}

async function preloadSelectedFile(
  params: RepoCodeParams,
  repo: RepoSummaryResponse,
  scope: string,
  path: string | null,
  version: RepositoryVersion,
  view: ViewId,
) {
  const { fileIdentity } = repoCodeCacheKeys(repo, scope, view, path, version)
  if (!path || !fileIdentity) return
  await repoFileResource.ensure(
    fileIdentity,
    repoCodeRefreshVersion(repo, version),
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
  if (file.content.kind === 'text' && isRepositoryMarkdownPath(file.path)) {
    const repository = { ...params, markdownPath: file.path, version: repositoryVersionSearch(version) }
    await prepareMarkdown([{ repository, source: file.content.text }])
  }
  return file
}
