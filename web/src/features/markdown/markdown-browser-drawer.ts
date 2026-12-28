import type { MarkdownDocument, MarkdownDrawing } from './markdown-drawing'

const LONGEST_DRAWING_MS = 10_000
const LONGEST_START_MS = 20_000
const IDLE_MS = 30_000
const START_RETRY_DELAYS_MS = [1_000, 5_000]

export function createBrowserDrawer(
  start: () => Worker,
  { idleMs = IDLE_MS, longestDrawingMs = LONGEST_DRAWING_MS, startRetryDelaysMs = START_RETRY_DELAYS_MS } = {},
) {
  let worker: Worker | null = null
  let loaded = false
  let idle: ReturnType<typeof setTimeout> | undefined
  let line: Promise<unknown> = Promise.resolve()

  function stop() {
    worker?.terminate()
    worker = null
  }

  async function ready(signal: AbortSignal) {
    if (worker) return worker
    for (const delay of [...startRetryDelaysMs, null]) {
      worker = start()
      try {
        await answerOf(worker, LONGEST_START_MS, signal)
        loaded = true
        return worker
      } catch (error) {
        stop()
        if (delay === null || signal.aborted) throw error
        await new Promise((resolve) => setTimeout(resolve, delay))
      }
    }
    throw new Error('The text could not be formatted.')
  }

  function next<T>(signal: AbortSignal, use: (drawer: Worker) => T | Promise<T>) {
    const turn = line.then(async () => {
      signal.throwIfAborted()
      clearTimeout(idle)
      try {
        return await use(await ready(signal))
      } finally {
        idle = setTimeout(stop, idleMs)
      }
    })
    line = turn.catch(() => {})
    return turn
  }

  return {
    draw: (document: MarkdownDocument, signal: AbortSignal) => next(signal, async (drawer): Promise<MarkdownDrawing> => {
      const answer = answerOf<MarkdownDrawing>(drawer, longestDrawingMs, signal)
      drawer.postMessage(document)
      try {
        return await answer
      } catch {
        stop()
        signal.throwIfAborted()
        return { kind: 'failed' }
      }
    }),
    load: () => void next(new AbortController().signal, () => {}).catch(() => {}),
    loaded: () => loaded,
  }
}

function answerOf<T>(worker: Worker, longestMs: number, signal: AbortSignal) {
  return new Promise<T>((resolve, reject) => {
    const settled = new AbortController()
    const fail = () => {
      settled.abort()
      reject(signal.aborted ? signal.reason as Error : new Error('The text could not be formatted.'))
    }
    const deadline = setTimeout(fail, longestMs)
    settled.signal.addEventListener('abort', () => clearTimeout(deadline))
    worker.addEventListener('message', ({ data }: MessageEvent<T>) => {
      settled.abort()
      resolve(data)
    }, { signal: settled.signal })
    worker.addEventListener('error', fail, { signal: settled.signal })
    signal.addEventListener('abort', fail, { signal: settled.signal })
    if (signal.aborted) fail()
  })
}
