import { displayRouteFilePath } from '../../lib/route-file'
import { repoFileResource } from './repo-file-cache'
import type { PreparedRepoFile, RepoFile } from './repo-file-highlight'

export function repositoryLandingPath(files: ReadonlyArray<{ path: string }>) {
  for (const candidate of ['README.html', 'README.md']) {
    const file = files.find((file) => displayRouteFilePath(file.path) === candidate)
    if (file) return displayRouteFilePath(file.path)
  }
  return null
}

const REBUILD_RETRY_DELAYS = [0, 250, 500, 1_000, 2_000] as const

export type RepoFileLoadResult =
  | {
      file: RepoFile
      pendingHighlight?: Promise<string | null>
      status: 'ready'
    }
  | { status: 'missing' | 'rebuilding' }

export async function loadRepoFileWhenReady({
  load,
  retryDelays = REBUILD_RETRY_DELAYS,
  signal,
}: {
  load: () => Promise<RepoFileLoadResult>
  retryDelays?: readonly number[]
  signal: AbortSignal
}): Promise<PreparedRepoFile | null> {
  for (const delay of retryDelays) {
    if (delay > 0) await abortableDelay(delay, signal)
    else throwIfAborted(signal)

    const result = await load()
    if (result.status === 'ready') {
      return { file: result.file, pendingHighlight: result.pendingHighlight }
    }
    if (result.status === 'missing') return null
  }

  throw new Error('Repository projection is still rebuilding. Try again shortly.')
}

export async function loadPreparedRepoFile({
  identity,
  load,
  retryDelays,
  signal,
  version,
}: {
  identity: string
  load: () => Promise<RepoFileLoadResult>
  retryDelays?: readonly number[]
  signal: AbortSignal
  version: string
}): Promise<RepoFile> {
  const prepared = await loadRepoFileWhenReady({ load, retryDelays, signal })
  if (!prepared) throw new Error('This file is no longer available in the current scoped view.')
  if (prepared.pendingHighlight) {
    attachPendingHighlight(identity, version, prepared.file, prepared.pendingHighlight, signal)
  }
  return prepared.file
}

function attachPendingHighlight(
  identity: string,
  version: string,
  file: RepoFile,
  pendingHighlight: Promise<string | null>,
  signal: AbortSignal,
) {
  const apply = (highlightedHtml: string) => {
    if (signal.aborted) return
    const current = repoFileResource.getSnapshot(identity)
    if (current.stale || current.pending || current.version !== version || current.value !== file) {
      return
    }
    repoFileResource.writeIfUnchanged(
      identity,
      current,
      { ...file, highlightedHtml },
      version,
    )
  }

  void pendingHighlight.then(
    (highlightedHtml) => {
      if (signal.aborted || highlightedHtml === null) return
      const current = repoFileResource.getSnapshot(identity)
      if (current.value === file) {
        apply(highlightedHtml)
        return
      }
      if (!current.pending) return
      const unsubscribe = repoFileResource.subscribe(identity, () => {
        unsubscribe()
        signal.removeEventListener('abort', unsubscribe)
        queueMicrotask(() => apply(highlightedHtml))
      })
      signal.addEventListener('abort', unsubscribe, { once: true })
    },
    () => {},
  )
}

function abortableDelay(delay: number, signal: AbortSignal) {
  return new Promise<void>((resolve, reject) => {
    throwIfAborted(signal)

    const onAbort = () => {
      clearTimeout(timeout)
      reject(abortError())
    }
    const timeout = setTimeout(() => {
      signal.removeEventListener('abort', onAbort)
      resolve()
    }, delay)
    signal.addEventListener('abort', onAbort, { once: true })
  })
}

function throwIfAborted(signal: AbortSignal) {
  if (signal.aborted) throw abortError()
}

function abortError() {
  const error = new Error('The request was aborted.')
  error.name = 'AbortError'
  return error
}
