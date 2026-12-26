import assert from 'node:assert/strict'
import test from 'node:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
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
