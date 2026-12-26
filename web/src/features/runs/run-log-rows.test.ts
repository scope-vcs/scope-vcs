import assert from 'node:assert/strict'
import test from 'node:test'
import { logTextRows, type LogColumns } from './run-log-rows'

const columns = (count: number, options: Partial<LogColumns> = {}): LogColumns => ({
  count,
  followsUnicodeBreaks: false,
  tabSize: 4,
  widthOf: (character) => (character >= '\u2e80' ? 2 : 1),
  ...options,
})

test('a line takes the rows that wrapping at words, or inside a word too long for a row, gives it', () => {
  assert.equal(logTextRows('', columns(10)), 1)
  assert.equal(logTextRows('ten chars!', columns(10)), 1)
  assert.equal(logTextRows('three words here', columns(10)), 2)
  assert.equal(logTextRows('aaaaaa bbbbbb cccccc', columns(10)), 3)
  assert.equal(logTextRows('x'.repeat(25), columns(10)), 3)
  assert.equal(logTextRows(`ab ${'x'.repeat(20)}`, columns(10)), 3)
  assert.equal(logTextRows(' '.repeat(50), columns(10)), 1)
  assert.equal(logTextRows('anything', columns(0)), 8)
})

test('rows end after hyphens, and after slashes only where the browser follows Unicode', () => {
  assert.equal(logTextRows('aaaa-bbbbbbbb', columns(8)), 2)
  assert.equal(logTextRows('aaaaaa bbb-cccccc', columns(10)), 2)
  assert.equal(logTextRows('aaaaaa bbb/ccccccccccc', columns(11)), 3)
  assert.equal(logTextRows('aaaaaa bbb/ccccccccccc', columns(11, { followsUnicodeBreaks: true })), 2)
})

test('tabs, wide characters and joined emoji take the columns they are drawn with', () => {
  assert.equal(logTextRows('\t\tabc', columns(11)), 1)
  assert.equal(logTextRows('\t\tabc', columns(10)), 2)
  assert.equal(logTextRows('編譯完成警告', columns(12)), 1)
  assert.equal(logTextRows('編譯完成警告', columns(11)), 2)
  assert.equal(logTextRows('👩\u200d👩\u200d👧'.repeat(5), columns(10)), 1)
  assert.equal(logTextRows('👩\u200d👩\u200d👧'.repeat(6), columns(10)), 2)
})
