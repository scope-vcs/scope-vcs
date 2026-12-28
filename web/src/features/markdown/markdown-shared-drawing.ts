import { createHash } from 'node:crypto'
import { createBoundedCache } from '../../lib/bounded-cache'
import { DrawersBusyError } from './markdown-drawers'
import { drawingLength, type MarkdownDocument, type MarkdownDrawing } from './markdown-drawing'

const SLOW_TEXT_REMEMBERED_MS = 5 * 60_000

export function createSharedMarkdownDrawing(draw: (document: MarkdownDocument) => Promise<MarkdownDrawing>, now = Date.now) {
  const drawings = createBoundedCache<string, MarkdownDrawing>({
    maxEntries: 512,
    maxWeight: 16 * 1024 * 1024,
    weightOf: (drawing) => 64 + drawingLength(drawing) * 2,
  })
  const slowUntil = createBoundedCache<string, number>({ maxEntries: 512 })
  const started = new Map<string, Promise<MarkdownDrawing>>()

  async function drawAndHold(key: string, slowKey: string, document: MarkdownDocument): Promise<MarkdownDrawing> {
    try {
      const drawing = await draw(document)
      drawings.set(key, drawing)
      return drawing
    } catch (error) {
      if (!(error instanceof DrawersBusyError)) slowUntil.set(slowKey, now() + SLOW_TEXT_REMEMBERED_MS)
      return { kind: 'late' }
    } finally {
      started.delete(key)
    }
  }

  return async function drawShared({ repository, source }: MarkdownDocument): Promise<MarkdownDrawing> {
    const { markdownPath, owner, repo, version } = repository ?? {}
    const key = hashOf([owner, repo, markdownPath, version?.request, version?.update, source])
    const slowKey = hashOf([owner?.toLowerCase(), repo?.toLowerCase(), markdownPath, source])
    const drawn = drawings.get(key) ?? started.get(key)
    if (drawn) return drawn
    if ((slowUntil.get(slowKey) ?? 0) > now()) return { kind: 'late' }
    const drawing = drawAndHold(key, slowKey, { repository, source })
    started.set(key, drawing)
    return drawing
  }
}

function hashOf(parts: Array<string | undefined>) {
  return createHash('sha256').update(JSON.stringify(parts)).digest('hex')
}
