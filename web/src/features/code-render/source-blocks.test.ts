import assert from 'node:assert/strict'
import test from 'node:test'
import { sourceBlocks } from './source-blocks'

test('source blocks keep every character and count only the lines a browser shows', () => {
  const rows = (count: number) => Array.from({ length: count }, (_, index) => `row ${index}\n`).join('')
  for (const source of ['', 'one', '\n\n', `\n${rows(199)}\n\n`, rows(400), `${rows(400)}end`, 'a\r\n'.repeat(401)]) {
    const blocks = sourceBlocks(source)
    assert.equal(blocks.map((block) => block.text).join(''), source)
    const shown = source.split('\n').length - (source.endsWith('\n') ? 1 : 0)
    assert.equal(blocks.reduce((sum, block) => sum + block.lineCount, 0), shown)
  }
})
