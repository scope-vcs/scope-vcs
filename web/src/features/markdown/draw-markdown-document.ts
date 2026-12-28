import { createIsomorphicFn } from '@tanstack/react-start'
import { perPage } from '../../lib/page-state'
import { createBrowserDrawer } from './markdown-browser-drawer'
import { isTooHeavyToDraw, type MarkdownDocument, type MarkdownDrawing } from './markdown-drawing'
import { drawMarkdownOnServer } from './markdown-drawing-server'

export const browserDrawer = perPage(() => createBrowserDrawer(() =>
  new Worker(new URL('./draw-markdown.worker.ts', import.meta.url), { type: 'module' })))

const draw = createIsomorphicFn()
  .server((document: MarkdownDocument, _signal: AbortSignal) => drawMarkdownOnServer(document))
  .client((document: MarkdownDocument, signal: AbortSignal) => browserDrawer().draw(document, signal))

export async function drawMarkdownDocument(document: MarkdownDocument, signal: AbortSignal): Promise<MarkdownDrawing> {
  return isTooHeavyToDraw(document.source) ? { kind: 'failed' } : draw(document, signal)
}
