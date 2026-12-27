import {
  getFiletypeFromFileName,
  getSingularPatch,
  hydratePartialDiff,
  parseDiffFromFile,
  type FileDiffMetadata,
  type FileDiffOptions,
  type FileOptions,
} from '@pierre/diffs'
import { preloadFile, preloadFileDiff } from '@pierre/diffs/ssr'
import { parentPort } from 'node:worker_threads'
import type { ReviewPlainDiff, ReviewPlainDiffRow } from '../../api/types'
import type {
  CodeRenderDiffInput,
  CodeRenderFileInput,
  CodeRenderPatchInput,
  CodeRenderWorkerInput,
  CodeRenderWorkerResult,
} from './code-render-contract'

const CODE_OPTIONS = {
  disableFileHeader: true,
  overflow: 'wrap',
  preferredHighlighter: 'highlights',
  tokenizeMaxLineLength: 1_000,
} satisfies FileOptions<undefined, undefined>

const DIFF_OPTIONS = {
  ...CODE_OPTIONS,
  diffStyle: 'unified',
  hunkSeparators: 'line-info-basic',
  lineDiffType: 'word',
  maxLineDiffLength: 512,
} satisfies FileDiffOptions<undefined, undefined>

async function renderDiff(input: CodeRenderDiffInput): Promise<CodeRenderWorkerResult> {
  const lang = codeLanguage(input.path)
  const fileDiff = parseDiffFromFile(
    { contents: input.oldText, lang, name: input.path },
    { contents: input.newText, lang, name: input.path },
  )
  return renderFileDiff(fileDiff, input.budget)
}

async function renderPatch(input: CodeRenderPatchInput): Promise<CodeRenderWorkerResult> {
  const fileDiff = fileDiffFromPatch(input.patch, input.path, input.oldLines, input.newLines)
  if (!fileDiff) return { kind: 'empty' }
  fileDiff.lang = codeLanguage(input.path)
  return renderFileDiff(fileDiff, input.budget)
}

async function renderFileDiff(
  fileDiff: FileDiffMetadata,
  budget: CodeRenderDiffInput['budget'],
): Promise<CodeRenderWorkerResult> {
  if (fileDiff.hunks.length === 0) {
    return { kind: 'empty' }
  }
  if (fileDiff.hunks.length > budget.maxHunks) {
    return { kind: 'omitted', reason: 'hunks' }
  }
  if (fileDiff.unifiedLineCount > budget.maxRenderedLines) {
    return { kind: 'omitted', reason: 'lines' }
  }

  const plain = plainDiff(fileDiff)
  const { prerenderedHTML } = await preloadFileDiff({
    fileDiff,
    options: {
      ...DIFF_OPTIONS,
      tokenizeMaxLength: budget.maxRenderedLines,
    },
  })
  const rendered = boundedHtml(prerenderedHTML, budget.maxOutputBytes)
  return rendered.kind === 'html' ? { ...rendered, plain } : rendered
}

function plainDiff({ additionLines, deletionLines, hunks }: FileDiffMetadata): ReviewPlainDiff {
  const rows: ReviewPlainDiffRow[] = []
  let shownNew = 0
  const addRows = (kind: ReviewPlainDiffRow['kind'], source: string[], from: number, count: number) => {
    for (let index = from; index < from + count; index++) {
      rows.push({ kind, line: index + 1, text: (source[index] ?? '').replace(/\r?\n$/, '') })
    }
  }
  const addUnchangedUntil = (end: number) => {
    const count = end - shownNew
    if (count === 1) addRows('context', additionLines, shownNew, 1)
    else if (count > 1) rows.push({ kind: 'gap', line: null, text: `${count} unmodified lines` })
  }
  const addMissingNewline = (kind: ReviewPlainDiffRow['kind']) =>
    rows.push({ kind, line: null, text: 'No newline at end of file' })

  for (const hunk of hunks) {
    let newIndex = Math.max(hunk.additionCount === 0 ? hunk.additionStart : hunk.additionStart - 1, 0)
    let oldIndex = Math.max(hunk.deletionCount === 0 ? hunk.deletionStart : hunk.deletionStart - 1, 0)
    addUnchangedUntil(newIndex)
    const last = hunk.hunkContent.at(-1)
    for (const content of hunk.hunkContent) {
      const additions = content.type === 'context' ? content.lines : content.additions
      const deletions = content.type === 'context' ? content.lines : content.deletions
      if (content.type === 'context') {
        addRows('context', additionLines, newIndex, additions)
        if (content === last && (hunk.noEOFCRAdditions || hunk.noEOFCRDeletions)) addMissingNewline('context')
      } else {
        addRows('deletion', deletionLines, oldIndex, deletions)
        if (content === last && deletions > 0 && hunk.noEOFCRDeletions) addMissingNewline('deletion')
        addRows('addition', additionLines, newIndex, additions)
        if (content === last && additions > 0 && hunk.noEOFCRAdditions) addMissingNewline('addition')
      }
      newIndex += additions
      oldIndex += deletions
    }
    shownNew = newIndex
  }
  addUnchangedUntil(additionLines.length)
  return { lineCount: Math.max(additionLines.length, deletionLines.length), rows }
}

function fileDiffFromPatch(
  patch: string,
  path: string,
  oldLineCount: number,
  newLineCount: number,
): FileDiffMetadata | null {
  if (!patch.startsWith('@@ ') && !patch.includes('\n@@ ')) return null
  const partial = getSingularPatch(patch)
  const oldLines = placeholderLines(oldLineCount)
  const newLines = placeholderLines(newLineCount)
  for (const hunk of partial.hunks) {
    let oldSource = hunk.deletionLineIndex
    let newSource = hunk.additionLineIndex
    let oldTarget = Math.max(hunk.deletionStart - 1, 0)
    let newTarget = Math.max(hunk.additionStart - 1, 0)
    for (const content of hunk.hunkContent) {
      const [deletions, additions] = content.type === 'context'
        ? [content.lines, content.lines]
        : [content.deletions, content.additions]
      for (let line = 0; line < deletions; line += 1) {
        oldLines[oldTarget++] = partial.deletionLines[oldSource++] ?? ''
      }
      for (let line = 0; line < additions; line += 1) {
        newLines[newTarget++] = partial.additionLines[newSource++] ?? ''
      }
    }
    if (oldTarget > oldLineCount || newTarget > newLineCount) {
      throw new Error('The file diff patch does not match its line counts.')
    }
  }
  partial.name = path
  partial.prevName = path
  partial.type = 'change'
  return hydratePartialDiff('merge', partial, {
    newFile: { contents: newLines.join(''), name: path },
    oldFile: { contents: oldLines.join(''), name: path },
  })
}

function placeholderLines(count: number) {
  const lines = Array.from({ length: count }, () => '\n')
  if (count > 0) lines[count - 1] = ' '
  return lines
}

async function renderFile(input: CodeRenderFileInput): Promise<CodeRenderWorkerResult> {
  const { prerenderedHTML } = await preloadFile({
    file: { contents: input.text, lang: codeLanguage(input.path), name: input.path },
    options: CODE_OPTIONS,
  })
  return boundedHtml(prerenderedHTML, input.budget.maxOutputBytes)
}

function codeLanguage(path: string) {
  const lowerPath = path.toLowerCase()
  if (lowerPath.endsWith('.sh')) return 'shellscript'
  const language = getFiletypeFromFileName(path)
  return language === 'text' ? getFiletypeFromFileName(lowerPath) : language
}

function boundedHtml(html: string, maxOutputBytes: number): CodeRenderWorkerResult {
  return Buffer.byteLength(html) > maxOutputBytes
    ? { kind: 'omitted', reason: 'output' }
    : { html, kind: 'html' }
}

const port = parentPort
if (!port) {
  throw new Error('The code renderer must run in a worker thread')
}

port.on('message', (input: CodeRenderWorkerInput) => {
  const rendered = input.kind === 'file'
    ? renderFile(input)
    : input.kind === 'patch' ? renderPatch(input) : renderDiff(input)
  rendered.then(
    (result) => port.postMessage(result),
    () => port.postMessage({ kind: 'error' } satisfies CodeRenderWorkerResult),
  )
})

port.postMessage({ kind: 'ready' })
