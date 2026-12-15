import type { RepoFileContentResponse } from '../../api/types.generated'
import { isRepositoryMarkdownPath } from '../../components/repository-markdown'
import {
  codeTextMetrics,
  type CodeRenderFileInput,
  type CodeRenderWorkerResult,
} from '../code-render/code-render-contract'
import { CodeRenderTransientError } from '../code-render/code-render-worker-pool'

export type RepoFile = RepoFileContentResponse & { highlightedHtml: string | null }

export type PreparedRepoFile = {
  file: RepoFile
  pendingHighlight?: Promise<string | null>
}

export const REPO_FILE_HIGHLIGHT_LIMITS = Object.freeze({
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

export function createRepoFileHighlighter({
  isolatedRender,
}: {
  isolatedRender: IsolatedFileRender
}) {
  let active = 0

  return function prepareRepoFileHighlight(
    file: RepoFileContentResponse,
    signal?: AbortSignal,
  ): PreparedRepoFile {
    signal?.throwIfAborted()
    const plain: RepoFile = { ...file, highlightedHtml: null }
    if (active >= REPO_FILE_HIGHLIGHT_LIMITS.maxConcurrentRenders) return { file: plain }
    const text = highlightableText(file)
    if (text === null) return { file: plain }

    active += 1
    const pendingHighlight = isolatedRender(
      {
        budget: { maxOutputBytes: REPO_FILE_HIGHLIGHT_LIMITS.maxOutputBytes },
        kind: 'file',
        path: file.path,
        text,
      },
      REPO_FILE_HIGHLIGHT_LIMITS.deadlineMs,
      signal,
    )
      .then((result) => {
        if (result.kind === 'html') return result.html
        if (result.kind === 'error') console.warn('[scope] file highlighting failed', file.path)
        return null
      })
      .catch((error: unknown) => {
        if (!signal?.aborted && !(error instanceof CodeRenderTransientError)) {
          console.warn('[scope] file highlighting failed', file.path, error)
        }
        return null
      })
      .finally(() => {
        active -= 1
      })
    return { file: plain, pendingHighlight }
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
