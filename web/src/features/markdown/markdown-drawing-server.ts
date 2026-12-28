import { serverLog } from '../../server/log'
import { createMarkdownDrawers } from './markdown-drawers'
import type { MarkdownDocument, MarkdownDrawing } from './markdown-drawing'
import { createSharedMarkdownDrawing } from './markdown-shared-drawing'

const drawShared = import.meta.env.PROD ? createSharedMarkdownDrawing(createMarkdownDrawers({
  entry: new URL('../_markdown/draw-markdown-process.mjs', import.meta.url),
  idleMs: 5 * 60_000,
  longestLine: 64,
  longestMs: 1_500,
  memoryMb: 256,
  most: 2,
  warn: (failure) => serverLog('warn', 'Markdown helper failed', failure),
})) : null

export async function drawMarkdownOnServer(document: MarkdownDocument): Promise<MarkdownDrawing> {
  return drawShared ? drawShared(document) : (await import('./draw-markdown')).drawMarkdown(document)
}
