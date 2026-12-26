const ONLY_ONE_COLUMN_CHARACTERS = /^[\x20-\x7e]*$/
const OPENING = '(<[{'
const NEVER_STARTS_A_ROW = '!),./:;?]}'
const WIDE_COLUMNS = 1.5
const MOST_COLUMNS_PER_CODE_UNIT = 4
const JOINING_CHARACTERS = /[\p{M}\p{EMod}\u200d]/u
const DRAWN_CHARACTERS = /.[\p{M}\p{EMod}]*(?:\u200d.[\p{M}\p{EMod}]*)*/gsu

export type LogColumns = {
  count: number
  followsUnicodeBreaks: boolean
  tabSize: number
  widthOf: (character: string) => number
}

export function logTextRows(text: string, columns: LogColumns): number {
  const count = Math.max(1, Math.floor(columns.count))
  if (!ONLY_ONE_COLUMN_CHARACTERS.test(text)) return mixedWidthRows(text, columns)
  let rows = 1
  let start = 0
  while (text.length - start > count) {
    let end = start + count
    while (end > start && !canBreak(text, end, columns.followsUnicodeBreaks)) end--
    if (end === start) end = start + count
    while (text[end] === ' ') end++
    if (end >= text.length) break
    start = end
    rows++
  }
  return rows
}

function canBreak(text: string, index: number, followsUnicodeBreaks: boolean) {
  const next = text[index] ?? ''
  if (next === ' ') return true
  const previous = text[index - 1] ?? ''
  if (previous === ' ') return true
  if (isWordCharacter(previous) || NEVER_STARTS_A_ROW.includes(next)) return false
  if (previous === '-') return !isDigit(next) || (!followsUnicodeBreaks && isWordCharacter(text[index - 2] ?? ''))
  if (previous === '?') return true
  if (previous === '/') return followsUnicodeBreaks && !isDigit(next)
  return OPENING.includes(next) && !OPENING.includes(previous)
}

function isWordCharacter(character: string) {
  return (character >= 'a' && character <= 'z')
    || (character >= 'A' && character <= 'Z')
    || isDigit(character)
    || character === '_'
}

function isDigit(character: string) {
  return character >= '0' && character <= '9'
}

function mixedWidthRows(text: string, { count, followsUnicodeBreaks, tabSize, widthOf }: LogColumns) {
  if (text.length * MOST_COLUMNS_PER_CODE_UNIT <= count) return 1
  const characters = JOINING_CHARACTERS.test(text) ? text.match(DRAWN_CHARACTERS) ?? [] : text
  let rows = 1
  let index = 0
  let used = 0
  let unbroken = 0
  let previousIsWide = false
  for (const character of characters) {
    const at = index
    index += character.length
    if (character === ' ' || character === '\t') {
      used = character === ' ' ? used + 1 : (Math.floor(used / tabSize) + 1) * tabSize
      unbroken = 0
      previousIsWide = false
      continue
    }
    const plain = character.length === 1 && character <= '~'
    const width = plain ? 1 : widthOf(character)
    const wide = width > WIDE_COLUMNS
    if (wide || previousIsWide || (plain && canBreak(text, at, followsUnicodeBreaks))) unbroken = 0
    if (used + width > count) {
      rows++
      unbroken = unbroken < used && unbroken + width <= count ? unbroken : 0
      used = unbroken
    }
    used += width
    unbroken += width
    previousIsWide = wide
  }
  return rows
}
