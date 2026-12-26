import { lineBlocks } from '../../lib/line-blocks'

const SOURCE_BLOCK_LINES = 100

export function sourceBlocks(source: string) {
  const sourceLines = source.match(/[^\n]*\n|[^\n]+/g) ?? ['']
  return lineBlocks(sourceLines, SOURCE_BLOCK_LINES).map(({ lines, start }) => ({
    lineCount: lines.length,
    start,
    text: lines.join(''),
  }))
}
