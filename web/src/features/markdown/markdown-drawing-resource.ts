import { onServer, perPage } from '../../lib/page-state'
import { routeDataDeadline, settlesBy } from '../../lib/route-data'
import { savesData } from '../../lib/when-idle'
import { createRepoResource, repoResourceKey } from '../repo-detail/repo-resource'
import { browserDrawer, drawMarkdownDocument } from './draw-markdown-document'
import { drawingLength, isLongForPage, isLongForWebsite, markdownMarks, type MarkdownDocument, type MarkdownDrawing } from './markdown-drawing'

const LONGEST_WAIT_MS = 600
const LEFT_FOR_THE_PAGE_MS = 150
const LONGEST_DRAWN_BY_WEBSITE_PER_PAGE = 8 * 1024
const MOST_MARKS_DRAWN_BY_PAGE_AT_ONCE = 8_000

const drawnByWebsite = perPage(() => ({ left: LONGEST_DRAWN_BY_WEBSITE_PER_PAGE }))

export const markdownDrawingResource = createRepoResource<MarkdownDrawing>({
  name: 'markdownDrawing',
  invalidatedBy: [],
  stopsUnwatched: true,
  maxEntries: 256,
  maxWeight: 24 * 1024 * 1024,
  weightOf: (drawing) => drawingLength(drawing) * 2,
})

export function markdownDrawingKey({ repository, source }: MarkdownDocument) {
  const { markdownPath = '', owner = '', repo = '', version } = repository ?? {}
  return repoResourceKey('markdown', owner, repo, version?.request ?? '', version?.update ?? '', markdownPath, source)
}

export async function prepareMarkdown(documents: MarkdownDocument[]) {
  const drawn = documents.filter(onServer ? leavesWebsite : leavesPage())
    .map((document) => ({ document, key: markdownDrawingKey(document) }))
  if (drawn.length === 0) return
  const waitsUntil = Math.min(Date.now() + LONGEST_WAIT_MS, onServer ? routeDataDeadline() - LEFT_FOR_THE_PAGE_MS : Number.POSITIVE_INFINITY)
  await settlesBy(waitsUntil, Promise.all(drawn.map(({ document, key }) =>
    markdownDrawingResource.ensure(key, '', (signal) => drawMarkdownDocument(document, signal)))))
  if (!onServer) return
  for (const { key } of drawn) {
    if ((markdownDrawingResource.peek(key)?.kind ?? 'late') === 'late') markdownDrawingResource.write(key, { kind: 'late' }, 'late')
  }
}

function leavesWebsite({ source }: MarkdownDocument) {
  if (isLongForWebsite(source)) return true
  return (drawnByWebsite().left -= source.length) < 0
}

function leavesPage() {
  const loaded = browserDrawer().loaded()
  let left = MOST_MARKS_DRAWN_BY_PAGE_AT_ONCE
  return ({ source }: MarkdownDocument) => {
    if (isLongForPage(source, loaded)) return true
    if (isLongForPage(source, true) && !savesData()) browserDrawer().load()
    return (left -= markdownMarks(source)) < 0
  }
}
