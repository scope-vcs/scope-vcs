import { drawMarkdown } from './draw-markdown'
import type { MarkdownDocument } from './markdown-drawing'

const PRACTICE_TEXT = `# Heading

A [link](other.md), **bold**, \`code\` and https://example.com

- item
- [x] done

1. first

> quote

| a | b |
|---|--:|
| 1 | 2 |

\`\`\`ts
code
\`\`\`
`

process.on('disconnect', () => process.exit())
process.on('message', (document: MarkdownDocument) => process.send?.(drawMarkdown(document)))
drawMarkdown({ source: PRACTICE_TEXT })
process.send?.('ready')
