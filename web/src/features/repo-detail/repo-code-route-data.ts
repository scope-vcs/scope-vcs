import { displayRouteFilePath } from '../../lib/route-file'
import type { RepoFile } from './repo-file-highlight'

const USUAL_SPELLING_FIRST = [/^README\.html$/, /^README\.md$/, /^readme\.html$/i, /^readme\.md$/i]

export function repositoryLandingPath(files: ReadonlyArray<{ path: string }>) {
  for (const name of USUAL_SPELLING_FIRST) {
    const file = files.find((file) => name.test(displayRouteFilePath(file.path)))
    if (file) return displayRouteFilePath(file.path)
  }
  return null
}

const REBUILD_RETRY_DELAYS = [0, 250, 500, 1_000, 2_000] as const

export type RepoFileLoadResult =
  | { file: RepoFile; status: 'ready' }
  | { status: 'missing' | 'rebuilding' }

export async function loadRepoFileWhenReady({
  load,
  retryDelays = REBUILD_RETRY_DELAYS,
  signal,
}: {
  load: () => Promise<RepoFileLoadResult>
  retryDelays?: readonly number[]
  signal: AbortSignal
}): Promise<RepoFile | null> {
  for (const delay of retryDelays) {
    if (delay > 0) await abortableDelay(delay, signal)
    else throwIfAborted(signal)

    const result = await load()
    if (result.status === 'ready') return result.file
    if (result.status === 'missing') return null
  }

  throw new Error('Repository projection is still rebuilding. Try again shortly.')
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
