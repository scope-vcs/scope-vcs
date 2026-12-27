import type { CSSProperties } from 'react'
import type { ReviewPlainDiff } from '@/api/types'
import { codeLineStyle } from '@/components/code-lines'
import type { ReviewDiffAnnotations } from './review-file-diff-drawer'
import { DIFF_NOTE_CLASS, reviewDiffSlotName } from './review-file-diff-lines'

export function PlainDiffView({ annotations, plain }: { annotations?: ReviewDiffAnnotations; plain: ReviewPlainDiff }) {
  const notes = new Map(annotations?.lines.map((line) => [reviewDiffSlotName(line), line.content]))
  return (
    <div className="plain-diff" style={{ '--line-digits': String(plain.lineCount).length } as CSSProperties}>
      {rowsWithSlots(plain).map(({ key, kind, line, slots, text }) => [
        <div data-kind={kind} data-line={line ?? undefined} key={key} style={codeLineStyle(text.length)}>
          {kind === 'gap' ? <span>{text}</span> : text}
        </div>,
        ...slots.filter((slot) => notes.has(slot)).map((slot) => (
          <div data-kind="note" key={slot}>
            <div className={DIFF_NOTE_CLASS}>{notes.get(slot)}</div>
          </div>
        )),
      ])}
    </div>
  )
}

function rowsWithSlots({ rows }: ReviewPlainDiff) {
  let addedSoFar = 0
  let previous = ''
  return rows.map((row) => {
    const { kind, line } = row
    previous = `${kind}-${line ?? `after-${previous}`}`
    if (line === null) return { ...row, key: previous, slots: [] }
    if (kind === 'addition') addedSoFar++
    if (kind === 'deletion') addedSoFar--
    const slots = [
      ...kind === 'deletion' ? [] : [reviewDiffSlotName({ line, side: 'new' })],
      ...kind === 'addition' ? [] : [reviewDiffSlotName({ line: kind === 'deletion' ? line : line - addedSoFar, side: 'old' })],
    ]
    return { ...row, key: previous, slots }
  })
}
