import assert from 'node:assert/strict'
import test from 'node:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { drawSafeMarkdown, SafeMarkdown } from './safe-markdown'

const shown = (text: string) => renderToStaticMarkup(createElement(SafeMarkdown, null, text))
const cells = (html: string) => html.split('<td').length - 1
const table = (columns: number, rows: string[]) => [`|${'h|'.repeat(columns)}`, `|${':-:|'.repeat(columns)}`, ...rows].join('\n')

test('short table rows are filled in, up to one limit for the whole document', () => {
  const honest = Array.from({ length: 600 }, (_, row) => row % 3 ? '|1|2|3|4|' : '|1|')
  assert.equal(cells(shown(table(4, honest))), 2_400)

  const short = Array.from({ length: 80 }, (_, row) => `|word${row}|`)
  const html = shown([table(80, short), table(80, short), table(4, ['|last|'])].join('\n\n'))
  assert.equal(cells(html), 80 * 80 + 80 + 4)
  assert.equal(html.match(/word\d+/g)?.length, 160)
})

test('text nested past the limit keeps its words', () => {
  const deepest = (html: string) => {
    let depth = 0
    return Math.max(...[...html.matchAll(/<(\/?)blockquote/g)].map(([, closing]) => closing ? depth-- : ++depth))
  }
  const nested = (levels: number) => shown(`${'>'.repeat(levels)} one **two** ![three](/four)\n${'>'.repeat(levels)}\n${'>'.repeat(levels)} five`)
  assert.equal(deepest(nested(90)), 90)
  assert.equal(deepest(nested(300)), 100)
  assert.match(nested(300).replace(/<[^>]*>/g, ''), /one\s+two\s+three\s+five/)
})

test('references repeat addresses and titles up to one limit for the whole document', () => {
  const linked = (html: string) => html.match(/<(a href|img src)="\/a/g)?.length ?? 0
  const address = `/a${'b'.repeat(998)}`
  const honest = shown(`${'[one][a] '.repeat(1_000)}\n\n[a]: /a/short/address "Title"`)
  assert.equal(linked(honest), 1_000)

  const html = shown(`> [a]: ${address} "${'t'.repeat(1_000)}"\n\n${'[*one*][a] ![two][a] '.repeat(40)}`)
  assert.equal(linked(html), 50)
  assert.equal(html.match(/<em>one<\/em>/g)?.length, 40)
  assert.equal(html.match(/two/g)?.length, 40)

  const long = `${'words '.repeat(25_000)}\n\n${'[one][a] '.repeat(170)}\n\n[a]: ${address}`
  assert.equal(linked(shown(long)), Math.floor(long.length / 1_000))
})

test('finished addresses have one limit for the whole document, however short they were typed', () => {
  const finished = `/acme/app/code?file=${'folder%2F'.repeat(600)}a`
  const html = renderToStaticMarkup(drawSafeMarkdown('[word](a) '.repeat(400), { urlTransform: () => finished }))
  assert.equal(html.match(/<a href="\/acme/g)?.length, Math.floor(1_000_000 / finished.length))
  assert.equal(html.match(/word/g)?.length, 400)
})
