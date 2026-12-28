import type { RepositoryMarkdownContext } from '../../components/repository-markdown'

export type MarkdownDocument = { repository?: RepositoryMarkdownContext; source: string }

type DrawnProperty = string | number | boolean | Record<string, string>

export type DrawnNode =
  | string
  | { attachment: string; label: string }
  | { children: DrawnNode[]; props: Record<string, DrawnProperty>; tag: string }

export type DrawnPart = { html: string } | { node: DrawnNode }

export type MarkdownDrawing =
  | { attachments: Array<[id: string, label: string]>; kind: 'drawn'; parts: DrawnPart[] }
  | { kind: 'failed' | 'late' }

const LONGEST_DRAWN_BY_WEBSITE = 2 * 1024
const MOST_MARKS = 120_000
const MOST_MARKS_DRAWN_BY_PAGE = { beforeWorker: 8_000, withWorker: 1_500 }
const DEEP_LINE = /(?:[-*+] |> ?|\d{1,9}[.)] ){40}/
const MOST_OPENING_MARKS_IN_PARAGRAPH = 400

export function isLongForWebsite(source: string) {
  return source.length > LONGEST_DRAWN_BY_WEBSITE || nestsDeeply(source)
}

export function isLongForPage(source: string, workerLoaded: boolean) {
  const most = workerLoaded ? MOST_MARKS_DRAWN_BY_PAGE.withWorker : MOST_MARKS_DRAWN_BY_PAGE.beforeWorker
  return markdownMarks(source) > most || nestsDeeply(source)
}

export function isTooHeavyToDraw(source: string) {
  return markdownMarks(source) > MOST_MARKS
}

export function markdownMarks(source: string) {
  return count(source, /[\n|[\]*_~`<>&\\-]/g, MOST_MARKS)
}

function nestsDeeply(source: string) {
  return DEEP_LINE.test(source) || source.split(/\n\s*\n/)
    .some((paragraph) => count(paragraph, /[*_~[]/g, MOST_OPENING_MARKS_IN_PARAGRAPH) > MOST_OPENING_MARKS_IN_PARAGRAPH)
}

function count(source: string, marks: RegExp, most: number) {
  let found = 0
  for (const mark of source.matchAll(marks)) if ((found += mark.length) > most) break
  return found
}

export function drawingLength(drawing: MarkdownDrawing) {
  return drawing.kind === 'drawn'
    ? drawing.parts.reduce((sum, part) => sum + ('html' in part ? part.html : JSON.stringify(part.node)).length, 0)
    : 0
}
