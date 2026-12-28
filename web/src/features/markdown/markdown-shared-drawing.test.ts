import assert from 'node:assert/strict'
import test from 'node:test'
import { DrawersBusyError } from './markdown-drawers'
import type { MarkdownDocument, MarkdownDrawing } from './markdown-drawing'
import { createSharedMarkdownDrawing } from './markdown-shared-drawing'

const repository = { markdownPath: 'docs/a.md', owner: 'ana', repo: 'app' }

test('a drawing is shared only for the same text at the same address', async () => {
  const drawn: MarkdownDocument[] = []
  const draw = createSharedMarkdownDrawing((document) => {
    drawn.push(document)
    return Promise.resolve<MarkdownDrawing>({ attachments: [], kind: 'drawn', parts: [{ html: JSON.stringify(document) }] })
  })
  const documents: MarkdownDocument[] = [
    { source: '[x](b.md)' },
    { source: '[x](c.md)' },
    { repository, source: '[x](b.md)' },
    { repository: { ...repository, owner: 'bo' }, source: '[x](b.md)' },
    { repository: { ...repository, repo: 'other' }, source: '[x](b.md)' },
    { repository: { ...repository, markdownPath: 'a.md' }, source: '[x](b.md)' },
    { repository: { ...repository, version: { request: 'r' } }, source: '[x](b.md)' },
    { repository: { ...repository, version: { update: 'r' } }, source: '[x](b.md)' },
  ]
  const together = await Promise.all([...documents, ...documents].map(draw))
  const later = await Promise.all(documents.map(draw))
  assert.equal(drawn.length, documents.length)
  assert.equal(new Set(together).size, documents.length)
  assert.deepEqual(later, together.slice(0, documents.length))
})

test('a text that was too slow is tried again after a while, however its address is written', async () => {
  let time = 0
  let tries = 0
  const draw = createSharedMarkdownDrawing(() => {
    tries += 1
    return Promise.reject(new Error('took too long'))
  }, () => time)
  const spellings = [repository, { ...repository, owner: 'ANA' }, { ...repository, repo: 'App' }, { ...repository, version: { request: 'r-1' } }]
  for (const spelling of spellings) assert.deepEqual(await draw({ repository: spelling, source: 'slow' }), { kind: 'late' })
  assert.equal(tries, 1)
  await draw({ repository: { ...repository, repo: 'other' }, source: 'slow' })
  assert.equal(tries, 2)
  time = 10 * 60_000
  await draw({ repository, source: 'slow' })
  assert.equal(tries, 3)
})

test('a text that found the line full is drawn the next time', async () => {
  const drawing = { attachments: [], kind: 'drawn', parts: [] } satisfies MarkdownDrawing
  const answers = [Promise.reject(new DrawersBusyError()), Promise.resolve(drawing)]
  const draw = createSharedMarkdownDrawing(() => answers.shift() ?? assert.fail('drawn again'))
  assert.deepEqual([await draw({ source: 'text' }), await draw({ source: 'text' })], [{ kind: 'late' }, drawing])
})
