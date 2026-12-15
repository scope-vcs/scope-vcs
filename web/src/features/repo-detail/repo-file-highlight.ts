import type { RepoFileContentResponse } from '../../api/types.generated'
import { isRepositoryMarkdownPath } from '../../components/repository-markdown'
import { createBoundedCache } from '../../lib/bounded-cache'
import {
  codeTextMetrics,
  type CodeRenderFileInput,
  type CodeRenderWorkerResult,
} from '../code-render/code-render-contract'
import { CodeRenderTransientError } from '../code-render/code-render-worker-pool'

export type RepoFile = RepoFileContentResponse & {
  highlightedHtml: string | null
  pendingHighlight?: Promise<string | null>
}

export const REPO_FILE_HIGHLIGHT_LIMITS = Object.freeze({
  cacheMaxBytes: 16 * 1024 * 1024,
  cacheMaxEntries: 128,
  deadlineMs: 1_500,
  maxConcurrentRenders: 2,
  maxInputBytes: 100 * 1024,
  maxInputLines: 2_000,
  maxOutputBytes: 2 * 1024 * 1024,
})

type IsolatedFileRender = (
  input: CodeRenderFileInput,
  deadlineMs: number,
  signal?: AbortSignal,
) => Promise<CodeRenderWorkerResult>

type HighlightCacheEntry = {
  html: string | null
  chars: number
}

export function createRepoFileHighlighter({
  cacheMaxBytes = REPO_FILE_HIGHLIGHT_LIMITS.cacheMaxBytes,
  cacheMaxEntries = REPO_FILE_HIGHLIGHT_LIMITS.cacheMaxEntries,
  isolatedRender,
}: {
  cacheMaxBytes?: number
  cacheMaxEntries?: number
  isolatedRender: IsolatedFileRender
}) {
  let active = 0
  const cache = createBoundedCache<string, HighlightCacheEntry>({
    maxEntries: cacheMaxEntries,
    maxWeight: cacheMaxBytes,
    weightOf: (entry) => entry.chars,
  })
  return function highlightRepoFile(
    file: RepoFileContentResponse,
    signal?: AbortSignal,
  ): RepoFile {
    signal?.throwIfAborted()
    const plain = { ...file, highlightedHtml: null }
    const text = highlightableText(file)
    if (text === null) return plain

    const cacheKey = file.oid ? `${file.path}\0${file.oid}` : null
    if (cacheKey) {
      const cached = cache.get(cacheKey)
      if (cached !== undefined) {
        return cached.html === null
          ? plain
          : { ...plain, pendingHighlight: Promise.resolve(cached.html) }
      }
    }
    if (active >= REPO_FILE_HIGHLIGHT_LIMITS.maxConcurrentRenders) return plain

    return { ...plain, pendingHighlight: render(file.path, text, cacheKey, signal) }
  }

  async function render(
    path: string,
    text: string,
    cacheKey: string | null,
    signal?: AbortSignal,
  ) {
    active += 1
    try {
      const result = await isolatedRender({
        budget: { maxOutputBytes: REPO_FILE_HIGHLIGHT_LIMITS.maxOutputBytes },
        kind: 'file',
        path,
        text,
      }, REPO_FILE_HIGHLIGHT_LIMITS.deadlineMs, signal)
      signal?.throwIfAborted()
      if (result.kind === 'error') {
        console.warn('[scope] file highlighting failed', path)
        return null
      }
      const html = result.kind === 'html' ? result.html : null
      if (cacheKey) {
        cache.set(cacheKey, { html, chars: html ? html.length * 2 : 64 })
      }
      return html
    } catch (error) {
      if (signal?.aborted) return null
      if (!(error instanceof CodeRenderTransientError)) {
        console.warn('[scope] file highlighting failed', path, error)
      }
      return null
    } finally {
      active -= 1
    }
  }
}

function highlightableText(file: RepoFileContentResponse) {
  if (file.content.kind !== 'text' || isRepositoryMarkdownPath(file.path)) return null
  if (file.content.text.length > REPO_FILE_HIGHLIGHT_LIMITS.maxInputBytes) return null
  const metrics = codeTextMetrics(file.content.text)
  return metrics.bytes > REPO_FILE_HIGHLIGHT_LIMITS.maxInputBytes ||
    metrics.lines > REPO_FILE_HIGHLIGHT_LIMITS.maxInputLines
    ? null
    : file.content.text
}
