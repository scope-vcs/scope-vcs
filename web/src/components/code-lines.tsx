import type { CSSProperties, ReactNode } from 'react'

const LETTER_SHIFTING_MAX_LINE_LENGTH = 1_000
const LONG_LINES = new RegExp(`^[^\\n]{${LETTER_SHIFTING_MAX_LINE_LENGTH + 1},}`, 'gm')
const UNSHIFTED_LETTERS = { fontVariantLigatures: 'no-contextual' } satisfies CSSProperties

export function codeLineStyle(length: number) {
  return length > LETTER_SHIFTING_MAX_LINE_LENGTH ? UNSHIFTED_LETTERS : undefined
}

export function CodeLines({ text }: { text: string }) {
  const parts: ReactNode[] = []
  let end = 0
  for (const { 0: line, index } of text.matchAll(LONG_LINES)) {
    parts.push(text.slice(end, index), <span key={index} style={UNSHIFTED_LETTERS}>{line}</span>)
    end = index + line.length
  }
  return <>{parts}{text.slice(end)}</>
}
