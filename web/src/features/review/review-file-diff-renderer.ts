import type {
  ReviewDiffBinarySide,
  ReviewDiffPresentation,
  ReviewDiffRenderBudget,
  ReviewDiffTextSide,
  ReviewFileDiff,
} from '../../api/types'
import type {
  ReviewFileContentResponse,
  ReviewFileDiffResponse,
} from '../../api/types.generated'
import { createHash } from 'node:crypto'
import { createBoundedCache } from '../../lib/bounded-cache'
import {
  codeTextMetrics,
  type CodeRenderDiffInput,
  type CodeRenderPatchInput,
  type CodeRenderWorkerResult,
} from '../code-render/code-render-contract'
import { CodeRenderTransientError } from '../code-render/code-render-worker-pool'

const REVIEW_FILE_DIFF_MAX_MIXED_TEXT_BYTES = 64 * 1024

type ReviewFileDiffRenderBudget = Readonly<{
  cachePresentations: boolean
  deadlineMs: number
  maxConcurrentRenders: number
  maxHunks: number
  maxInputBytes: number
  maxInputLineBytes: number
  maxInputLines: number
  maxOutputBytes: number
  maxRenderedLines: number
}>

export const REVIEW_FILE_DIFF_RENDER_BUDGETS: Readonly<Record<
  ReviewDiffRenderBudget,
  ReviewFileDiffRenderBudget
>> = Object.freeze({
  full: Object.freeze({
    cachePresentations: false,
    deadlineMs: 10_000,
    maxConcurrentRenders: 1,
    maxHunks: 2_000,
    maxInputBytes: 2 * 1024 * 1024,
    maxInputLineBytes: 1024 * 1024,
    maxInputLines: 200_000,
    maxOutputBytes: 8 * 1024 * 1024,
    maxRenderedLines: 20_000,
  }),
  standard: Object.freeze({
    cachePresentations: true,
    deadlineMs: 1_500,
    maxConcurrentRenders: 2,
    maxHunks: 64,
    maxInputBytes: 256 * 1024,
    maxInputLineBytes: 16 * 1024,
    maxInputLines: 4_000,
    maxOutputBytes: 256 * 1024,
    maxRenderedLines: 800,
  }),
})

export const REVIEW_FILE_DIFF_MAX_CONCURRENT_RENDERS = Object.values(REVIEW_FILE_DIFF_RENDER_BUDGETS)
  .reduce((renders, budget) => renders + budget.maxConcurrentRenders, 0)

type IsolatedReviewDiffRender = (
  input: CodeRenderDiffInput | CodeRenderPatchInput,
  deadlineMs: number,
  signal?: AbortSignal,
) => Promise<CodeRenderWorkerResult>

type ReviewDiffAdmissionState = Record<ReviewDiffRenderBudget, number>

export function createReviewFileDiffRenderer({
  isolatedRender,
  state = { full: 0, standard: 0 },
}: {
  isolatedRender: IsolatedReviewDiffRender
  state?: ReviewDiffAdmissionState
}) {
  const presentations = createBoundedCache<string, Exclude<CodeRenderWorkerResult, { kind: 'error' }>>({
    maxEntries: 64,
    maxWeight: 8 * 1024 * 1024,
    weightOf: (result) => result.kind === 'html' ? result.html.length * 2 + JSON.stringify(result.plain ?? null).length * 2 : 64,
  })
  return async function renderReviewFileDiff(
    diff: ReviewFileDiffResponse,
    budgetName: ReviewDiffRenderBudget,
    signal?: AbortSignal,
    includePlain = false,
  ): Promise<ReviewFileDiff> {
    signal?.throwIfAborted()
    const budget = REVIEW_FILE_DIFF_RENDER_BUDGETS[budgetName]
    const base = reviewFileDiffBase(diff)
    const contentPresentation = nonTextPresentation(diff)
    if (contentPresentation) {
      return { ...base, presentation: contentPresentation }
    }

    const source = renderSource(diff)
    const { newMetrics, oldMetrics } = source
    if (
      oldMetrics.bytes + newMetrics.bytes > budget.maxInputBytes ||
      Math.max(oldMetrics.maxLineBytes, newMetrics.maxLineBytes) >
        budget.maxInputLineBytes
    ) {
      return { ...base, presentation: { budget: budgetName, kind: 'omitted', reason: 'input' } }
    }
    if (oldMetrics.lines + newMetrics.lines > budget.maxInputLines) {
      return { ...base, presentation: { budget: budgetName, kind: 'omitted', reason: 'lines' } }
    }
    const key = budget.cachePresentations
      ? createHash('sha256')
          .update(JSON.stringify([RENDERER_VERSION, budget, diff.path, ...source.cacheParts]))
          .digest('hex')
      : null
    const cached = key === null ? undefined : presentations.get(key)
    if (cached) {
      return { ...base, presentation: budgetedPresentation(cached, budgetName, includePlain) }
    }
    if (state[budgetName] >= budget.maxConcurrentRenders) {
      throw new CodeRenderTransientError('busy')
    }

    state[budgetName] += 1
    try {
      const renderBudget = {
        maxHunks: budget.maxHunks,
        maxOutputBytes: budget.maxOutputBytes,
        maxRenderedLines: budget.maxRenderedLines,
      }
      const presentation = await isolatedRender(
        source.kind === 'patch'
          ? {
              budget: renderBudget,
              kind: 'patch',
              newLines: newMetrics.lines,
              oldLines: oldMetrics.lines,
              patch: source.patch,
              path: diff.path,
            }
          : {
              budget: renderBudget,
              kind: 'diff',
              newText: source.newText,
              oldText: source.oldText,
              path: diff.path,
            },
        budget.deadlineMs,
        signal,
      )
      signal?.throwIfAborted()
      if (presentation.kind === 'error') {
        throw new Error('This file diff could not be rendered.')
      }
      if (key !== null) presentations.set(key, presentation)
      return { ...base, presentation: budgetedPresentation(presentation, budgetName, includePlain) }
    } finally {
      state[budgetName] -= 1
    }
  }
}

const RENDERER_VERSION = 'pierre-1.6.1-v3'

function budgetedPresentation(
  result: Exclude<CodeRenderWorkerResult, { kind: 'error' }>,
  budget: ReviewDiffRenderBudget,
  includePlain: boolean,
): ReviewDiffPresentation {
  if (result.kind === 'html') return includePlain ? result : { html: result.html, kind: 'html' }
  return result.kind === 'omitted' ? { ...result, budget } : result
}

function reviewFileDiffBase(diff: ReviewFileDiffResponse) {
  return {
    kind: diff.kind,
    new_mode: diff.new_mode,
    old_mode: diff.old_mode,
    old_path: diff.old_path,
    path: diff.path,
  }
}

function nonTextPresentation(
  diff: ReviewFileDiffResponse,
): ReviewDiffPresentation | null {
  const binary = binarySides(diff)
  if (binary.length === 0) return null

  const text = textSides(diff, REVIEW_FILE_DIFF_MAX_MIXED_TEXT_BYTES)
  return text.length > 0
    ? { binary, kind: 'mixed', text }
    : { kind: 'binary', sides: binary }
}

function binarySides(diff: ReviewFileDiffResponse): ReviewDiffBinarySide[] {
  return [
    binarySide('Old', diff.old_content),
    binarySide('New', diff.new_content),
  ].filter((side): side is ReviewDiffBinarySide => side !== null)
}

function binarySide(
  label: ReviewDiffBinarySide['label'],
  content: ReviewFileContentResponse | null,
): ReviewDiffBinarySide | null {
  return content?.kind === 'binary'
    ? { label, oid: content.oid, sizeBytes: content.size_bytes }
    : null
}

function textSides(
  diff: ReviewFileDiffResponse,
  maxBytes: number,
): ReviewDiffTextSide[] {
  return [
    textSide('Old', diff.old_content, maxBytes),
    textSide('New', diff.new_content, maxBytes),
  ].filter((side): side is ReviewDiffTextSide => side !== null)
}

function textSide(
  label: ReviewDiffTextSide['label'],
  content: ReviewFileContentResponse | null,
  maxBytes: number,
): ReviewDiffTextSide | null {
  if (content?.kind !== 'text') return null
  const { content: excerpt, truncated } = boundedText(content.text, maxBytes)
  return { content: excerpt, label, truncated }
}

function boundedText(text: string, maxBytes: number) {
  let bytes = 0
  let content = ''
  for (const character of text) {
    const characterBytes = Buffer.byteLength(character)
    if (bytes + characterBytes > maxBytes) {
      return { content, truncated: true }
    }
    bytes += characterBytes
    content += character
  }
  return { content, truncated: false }
}

function textContent(content: ReviewFileContentResponse | null) {
  return content?.kind === 'text' ? content.text : ''
}

function renderSource(diff: ReviewFileDiffResponse) {
  if (diff.patch) {
    const { new_text: newText, old_text: oldText, unified } = diff.patch
    return {
      cacheParts: [{ newLines: newText.lines, oldLines: oldText.lines, patch: unified }],
      kind: 'patch' as const,
      newMetrics: { bytes: newText.bytes, lines: newText.lines, maxLineBytes: newText.max_line_bytes },
      oldMetrics: { bytes: oldText.bytes, lines: oldText.lines, maxLineBytes: oldText.max_line_bytes },
      patch: unified,
    }
  }
  const oldText = textContent(diff.old_content)
  const newText = textContent(diff.new_content)
  return {
    cacheParts: [oldText, newText],
    kind: 'text' as const,
    newMetrics: codeTextMetrics(newText),
    newText,
    oldMetrics: codeTextMetrics(oldText),
    oldText,
  }
}
