import type { RequestRevisionListResponse, ZoneId } from '@/api/types.generated'

export function requestPreviewFile(
  { comparison, review_revision_id }: Pick<RequestRevisionListResponse, 'comparison' | 'review_revision_id'>,
  revision: string,
  head: string,
  base: string,
  zones: readonly ZoneId[] | 'all',
) {
  if (review_revision_id !== revision || comparison?.revision_id !== revision ||
    comparison.mode !== 'request' || comparison.inspection === 'Unavailable' ||
    comparison.head_oid !== head || comparison.base_oid !== base) return null

  let first = null
  let deletion = null
  for (const file of comparison.files) {
    if (zones !== 'all' && !zones.includes(file.label)) continue
    first ??= file
    if (file.lines.kind !== 'text') continue
    if (file.lines.additions > 0) return file
    if (file.lines.deletions > 0) deletion ??= file
  }
  return deletion ?? first
}

type PreviewLine = { number: number; text: string; change: 'added' | 'removed' | null }

export function requestPreviewLines(patch: string): PreviewLine[] {
  const header = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@.*\n/m.exec(patch)
  if (!header) return []
  const start = header.index + header[0].length
  const end = patch.indexOf('\n@@ ', start)
  const hunk = patch.slice(start, end < 0 ? undefined : end)
  const added = hunk.startsWith('+') || hunk.includes('\n+')
  const marker = added ? '+' : '-'
  let number = Number(added ? header[2] : header[1])
  const lines: PreviewLine[] = []
  const newFile = header[1] === '0'
  let focus = -1
  for (const [line] of hunk.matchAll(/[^\n]+/g)) {
    if (line[0] !== ' ' && line[0] !== marker) continue
    const changed = line[0] === marker
    const text = line.length > 161 ? line.slice(1, 161) + '…' : line.slice(1).replace(/\r$/, '')
    if (changed && focus < 0 && !(newFile && /^\s*(?:import\b|from\b|$)/.test(text))) focus = lines.length
    lines.push({ number: number++, text, change: changed ? added ? 'added' : 'removed' : null })
    if (focus < 0 && lines.length >= 20) break
    if (focus >= 0 && lines.length >= Math.max(3, focus + (newFile ? 5 : 2))) break
  }
  if (newFile) return focus < 0 ? lines.slice(0, 3) : lines.slice(focus)
  if (focus < 0) return []
  return lines.slice(-3)
}
