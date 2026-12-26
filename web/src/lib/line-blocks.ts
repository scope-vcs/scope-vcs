export type LineBlock<Line> = { start: number; lines: Line[] }

export function lineBlocks<Line>(lines: readonly Line[], size: number): LineBlock<Line>[] {
  const blocks: LineBlock<Line>[] = []
  for (let start = 0; start < lines.length; start += size) {
    blocks.push({ start, lines: lines.slice(start, start + size) })
  }
  return blocks
}
