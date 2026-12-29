import assert from 'node:assert/strict'
import type { ChildProcess } from 'node:child_process'
import { subscribe } from 'node:diagnostics_channel'
import { EventEmitter, on, once } from 'node:events'
import { copyFileSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { pathToFileURL } from 'node:url'
import test, { after } from 'node:test'
import { setTimeout as delay } from 'node:timers/promises'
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
    if (source === 'who draws') source = String(process.pid)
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
const drawers = (longestMs = 60_000, file = entry, idleMs = 50) => createMarkdownDrawers({
  entry: pathToFileURL(file), idleMs, longestLine: 2, longestMs, memoryMb: 64, most: 1, warn: ({ reason }) => warnings.push(reason),
})
const starts = new EventEmitter()
subscribe('tracing:child_process.spawn:end', (message) => {
  const helper = (message as { process: ChildProcess }).process
  starts.emit(helper.spawnargs.at(-1) ?? '', helper)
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

test('an unused helper stands by before the first text, after a quiet spell and after one died', { timeout: 20_000 }, async () => {
  const file = path.join(directory, 'stands-by.mjs')
  copyFileSync(entry, file)
  const started = on(starts, file)
  const nextHelper = async (): Promise<ChildProcess> => ((await started.next()).value as [ChildProcess])[0]
  const draw = drawers(60_000, file)
  const first = await nextHelper()
  assert.deepEqual(await draw({ source: 'who draws' }), drawn(String(first.pid)))
  const second = await nextHelper()
  assert.equal(first.killed, true)
  await once(second, 'message')
  second.kill('SIGKILL')
  const third = await nextHelper()
  assert.deepEqual(await draw({ source: 'who draws' }), drawn(String(third.pid)))
})

test('a helper that cannot start is reported and not started again at once', { timeout: 20_000 }, async () => {
  const file = path.join(directory, 'missing.mjs')
  const started = once(starts, file) as Promise<[ChildProcess]>
  let count = 0
  starts.on(file, () => { count += 1 })
  warnings.length = 0
  drawers(60_000, file, 60_000)
  await once((await started)[0], 'exit')
  await delay(50)
  assert.deepEqual(warnings, ['ended'])
  assert.equal(count, 1)
})
