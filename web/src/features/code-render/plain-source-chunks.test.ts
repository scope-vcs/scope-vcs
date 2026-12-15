import assert from 'node:assert/strict'
import test from 'node:test'
import { splitPlainSourceChunks } from './plain-source-chunks'

test('splitPlainSourceChunks preserves exact text and line counts across edge cases', () => {
  assert.equal(splitPlainSourceChunks('small\nfile\n'), null)

  for (const sample of [
    'line1\n\nline3\n\n\nline6\n',
    'line1\n\nline3\n\n\nline6',
    '\n\n\n\n\n',
    'a\r\n\r\nb\r\nc\r\n',
    'one\ntwo\nthree\nfour\nfive\n',
  ]) {
    const chunks = splitPlainSourceChunks(sample, { linesPerChunk: 2, thresholdBytes: 1 })
    assert.ok(chunks !== null && chunks.length > 1)
    assert.equal(chunks.map((chunk) => chunk.text).join(''), sample)
    const expectedLines = sample.endsWith('\n')
      ? sample.split('\n').length - 1
      : sample.split('\n').length
    assert.equal(
      chunks.reduce((sum, chunk) => sum + chunk.lines, 0),
      expectedLines,
    )
  }
})
