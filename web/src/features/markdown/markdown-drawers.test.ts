import assert from 'node:assert/strict'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { pathToFileURL } from 'node:url'
import test, { after } from 'node:test'
import { createMarkdownDrawers } from './markdown-drawers'

const directory = mkdtempSync(path.join(tmpdir(), 'scope-drawers-'))
const entry = path.join(directory, 'drawer.mjs')
writeFileSync(entry, `
  import { spawnSync } from 'node:child_process'
  import { readFileSync, writeFileSync } from 'node:fs'
  const refused = (use) => { try { return use()?.error?.code ?? 'allowed' } catch ({ code }) { return code } }
  process.on('disconnect', () => process.exit())
  process.on('message', ({ source }) => {
    if (source === 'dies') process.exit(1)
    if (source === 'never ends') for (;;);
    if (source === 'reaches out') source = JSON.stringify([
      refused(() => writeFileSync('written', '')), refused(() => spawnSync('true')), refused(() => readFileSync('/proc/' + process.ppid + '/environ')),
      Object.keys(process.env).filter((name) => /SECRET|KEY|TOKEN|URL/.test(name)),
    ])
    process.send({ kind: 'drawn', attachments: [], parts: [{ html: source }] })
  })
  process.send('ready')
`)
after(() => rmSync(directory, { recursive: true }))

const warnings: string[] = []
const drawers = (longestMs = 60_000) => createMarkdownDrawers({
  entry: pathToFileURL(entry), idleMs: 50, longestLine: 2, longestMs, memoryMb: 64, most: 1, warn: ({ reason }) => warnings.push(reason),
})
const drawn = (html: string) => ({ kind: 'drawn', attachments: [], parts: [{ html }] })

test('a text that dies or never ends fails alone, is reported once and leaves the next text its turn', async () => {
  const draw = drawers()
  warnings.length = 0
  for (const source of ['dies', 'dies']) {
    await assert.rejects(draw({ source }))
    assert.deepEqual(await draw({ source: 'next' }), drawn('next'))
  }
  assert.deepEqual(warnings, ['ended'])
  await assert.rejects(drawers(50)({ source: 'never ends' }), /took too long/)
})

test('waiting texts are drawn shortest first, and the line has an end', async () => {
  const draw = drawers()
  const finished: string[] = []
  const answers = await Promise.allSettled(['first', 'the longest', 'short', 'too many'].map(async (source) => {
    await draw({ source })
    finished.push(source)
  }))
  assert.deepEqual(finished, ['first', 'short', 'the longest'])
  assert.deepEqual(answers.map(({ status }) => status), ['fulfilled', 'fulfilled', 'fulfilled', 'rejected'])
})

test('a helper cannot write files, start programs or see what the website knows', async () => {
  process.env.SCOPE_TEST_SECRET = 'secret'
  try {
    assert.deepEqual(await drawers()({ source: 'reaches out' }), drawn('["ERR_ACCESS_DENIED","ERR_ACCESS_DENIED","ERR_ACCESS_DENIED",[]]'))
  } finally {
    delete process.env.SCOPE_TEST_SECRET
  }
})
