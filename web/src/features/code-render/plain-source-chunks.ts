export const PLAIN_SOURCE_CHUNK_THRESHOLD_BYTES = 8 * 1024
export const PLAIN_SOURCE_CHUNK_LINES = 100
export const PLAIN_SOURCE_LINE_HEIGHT_PX = 20

export type PlainSourceChunk = {
  lines: number
  offset: number
  text: string
}

export function splitPlainSourceChunks(
  source: string,
  {
    linesPerChunk = PLAIN_SOURCE_CHUNK_LINES,
    thresholdBytes = PLAIN_SOURCE_CHUNK_THRESHOLD_BYTES,
  }: {
    linesPerChunk?: number
    thresholdBytes?: number
  } = {},
): PlainSourceChunk[] | null {
  if (source.length <= thresholdBytes) return null
  const chunks: PlainSourceChunk[] = []
  let start = 0
  let lines = 0
  for (let index = 0; index < source.length; index += 1) {
    if (source.charCodeAt(index) === 10) {
      lines += 1
      if (lines === linesPerChunk) {
        chunks.push({ lines, offset: start, text: source.slice(start, index + 1) })
        start = index + 1
        lines = 0
      }
    }
  }
  if (start < source.length) {
    const trailingLines = source.charCodeAt(source.length - 1) === 10 ? lines : lines + 1
    chunks.push({ lines: trailingLines, offset: start, text: source.slice(start) })
  }
  return chunks.length > 1 ? chunks : null
}
