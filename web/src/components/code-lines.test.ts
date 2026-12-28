import assert from 'node:assert/strict'
import test from 'node:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { CodeSourceView } from '../features/code-render/prerendered-code'
import { CodeLines } from './code-lines'

test('only lines long enough to freeze the browser lose letter shifting, and no character is lost', () => {
  const shown = (text: string) => renderToStaticMarkup(createElement(CodeLines, { text }))
  const unshifted = (text: string) => [...shown(text).matchAll(/<span[^>]*no-contextual[^>]*>([^<]*)<\/span>/g)].map(([, line]) => line)
  const ordinary = 'a'.repeat(1_000)
  const long = 'word '.repeat(300)
  assert.equal(shown(`\nconst a = 1\r\n${ordinary}\n`), `\nconst a = 1\r\n${ordinary}\n`)
  for (const text of [long, `${long}\n`, `\n${long}\r\n${ordinary}\n\n${long}\n${long}\nend`]) {
    assert.deepEqual(unshifted(text).map((line) => line?.trimEnd()), text.split('\n').filter((line) => line.length > 1_000).map((line) => line.trimEnd()))
    assert.equal(shown(text).replace(/<[^>]*>/g, ''), text)
  }
})

test('a file too large to color keeps its long lines from freezing the browser and every line break single', () => {
  const long = '{"icon":"😀","name":"שלום",} '.repeat(100)
  const source = `${'const a = 1\n'.repeat(150)}${long}\r\n${'const b = 2\n'.repeat(150)}`
  const shown = renderToStaticMarkup(createElement(CodeSourceView, { highlightedHtml: null, source }))
  const parsedLineBreaks = (value: string) => value.replace(/\r\n?/g, '\n')
  const text = (html: string) => html.replace(/<[^>]*>/g, '').replaceAll('&quot;', '"')
  const unshifted = [...shown.matchAll(/<span[^>]*no-contextual[^>]*>([^<]*)<\/span>/g)].map(([, line = '']) => text(line))
  assert.deepEqual(unshifted, [long])
  assert.equal(text(parsedLineBreaks(shown)), parsedLineBreaks(source))
})
