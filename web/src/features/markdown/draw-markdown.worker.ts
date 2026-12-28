import { drawMarkdown } from './draw-markdown'
import type { MarkdownDocument } from './markdown-drawing'

self.onmessage = ({ data }: MessageEvent<MarkdownDocument>) => self.postMessage(drawMarkdown(data))
self.postMessage('ready')
