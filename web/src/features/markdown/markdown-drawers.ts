import { spawn, type ChildProcess } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import type { MarkdownDocument, MarkdownDrawing } from './markdown-drawing'

const STARTUP_DEADLINE_MS = 10_000
const BETWEEN_WARNINGS_MS = 60_000
const WITHOUT_CRASH_FILES_AND_AFTER_THE_WEBSITE = 'ulimit -c 0; exec nice -n 10 "$@"'

type Drawer = { process: ChildProcess; ready: Promise<void> }
type Waiting = { document: MarkdownDocument; reject: (error: unknown) => void; resolve: (drawing: MarkdownDrawing) => void }

export class DrawersBusyError extends Error {}

export function createMarkdownDrawers({ entry, idleMs, longestLine, longestMs, memoryMb, most, warn }: {
  entry: URL
  idleMs: number
  longestLine: number
  longestMs: number
  memoryMb: number
  most: number
  warn: (failure: { reason: string; unreported: number }) => void
}) {
  const idle = new Map<Drawer, ReturnType<typeof setTimeout> | undefined>()
  const line: Waiting[] = []
  let busy = 0
  let replacing: ReturnType<typeof setTimeout> | undefined
  let quietUntil = 0
  let unreported = 0

  function start(): Drawer {
    const file = fileURLToPath(entry)
    const child = spawn('/bin/sh', [
      '-c', WITHOUT_CRASH_FILES_AND_AFTER_THE_WEBSITE, 'sh',
      process.execPath, '--permission', `--allow-fs-read=${file}`, `--max-old-space-size=${memoryMb}`, file,
    ], {
      env: { NODE_ENV: 'production', PATH: process.env.PATH },
      serialization: 'advanced',
      stdio: ['ignore', 'ignore', 'ignore', 'ipc'],
    })
    child.unref()
    child.channel?.unref()
    const drawer = { process: child, ready: answerOf<unknown>(child, STARTUP_DEADLINE_MS, 'did not start').then(() => {}) }
    child.on('error', () => replaceLater(drawer))
    child.on('exit', () => replaceLater(drawer))
    return drawer
  }

  async function standBy() {
    if (busy > 0 || idle.size > 0) return
    try {
      const drawer = start()
      idle.set(drawer, undefined)
      await drawer.ready.catch((error) => {
        drawer.process.kill('SIGKILL')
        throw error
      })
    } catch (error) {
      report(error)
    }
  }

  function replaceLater(drawer: Drawer) {
    take(drawer)
    clearTimeout(replacing)
    replacing = setTimeout(() => void standBy(), idleMs).unref()
  }

  function take(drawer: Drawer | undefined) {
    if (!drawer) return undefined
    clearTimeout(idle.get(drawer))
    idle.delete(drawer)
    return drawer
  }

  function keep(drawer: Drawer) {
    idle.set(drawer, setTimeout(() => {
      take(drawer)?.process.kill('SIGKILL')
      void standBy()
    }, idleMs).unref())
  }

  function report(error: unknown) {
    if (Date.now() < quietUntil) {
      unreported += 1
      return
    }
    warn({ reason: error instanceof Error ? error.message : 'unknown', unreported })
    quietUntil = Date.now() + BETWEEN_WARNINGS_MS
    unreported = 0
  }

  async function drawWith(drawer: Drawer, document: MarkdownDocument) {
    try {
      await drawer.ready
      const answer = answerOf<MarkdownDrawing>(drawer.process, longestMs, 'took too long')
      drawer.process.send(document)
      const drawing = await answer
      keep(drawer)
      return drawing
    } catch (error) {
      drawer.process.kill('SIGKILL')
      report(error)
      throw error
    }
  }

  async function drawShortestNext() {
    if (busy >= most) return
    const shortest = Math.min(...line.map(({ document }) => document.source.length))
    const [next] = line.splice(line.findIndex(({ document }) => document.source.length === shortest), 1)
    if (!next) return
    busy += 1
    try {
      next.resolve(await drawWith(take(idle.keys().next().value) ?? start(), next.document))
    } catch (error) {
      next.reject(error)
    } finally {
      busy -= 1
      void drawShortestNext()
    }
  }

  void standBy()

  return function draw(document: MarkdownDocument) {
    return new Promise<MarkdownDrawing>((resolve, reject) => {
      if (line.length >= longestLine) return reject(new DrawersBusyError('Too many texts are waiting to be formatted.'))
      line.push({ document, reject, resolve })
      void drawShortestNext()
    })
  }
}

function answerOf<T>(child: ChildProcess, longestMs: number, slow: string) {
  return new Promise<T>((resolve, reject) => {
    const settle = (outcome: () => void) => {
      clearTimeout(deadline)
      child.off('message', onMessage)
      child.off('error', onEnd)
      child.off('exit', onEnd)
      outcome()
    }
    const onMessage = (answer: unknown) => settle(() => resolve(answer as T))
    const onEnd = () => settle(() => reject(new Error('ended')))
    const deadline = setTimeout(() => settle(() => reject(new Error(slow))), longestMs).unref()
    child.once('message', onMessage)
    child.once('error', onEnd)
    child.once('exit', onEnd)
  })
}
