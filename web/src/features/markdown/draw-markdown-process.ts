import { drawMarkdown } from './draw-markdown'
import type { MarkdownDocument } from './markdown-drawing'

process.on('disconnect', () => process.exit())
process.on('message', (document: MarkdownDocument) => process.send?.(drawMarkdown(document)))
process.send?.('ready')
